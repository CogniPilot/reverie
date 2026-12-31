//! One launch can consume one durable publication. The writer supplies its
//! original acknowledgement and the adapter supplies current observations.

mod placement;
pub mod preparation;
mod retention;
mod writer;
pub use placement::{LaunchPath, LaunchPlacement, LaunchRequest, Transport};
pub use retention::LaunchRetention;
pub(crate) use retention::LaunchSlots;
use retention::Registration;
pub use writer::{Retirement, WriterAdmission};
use writer::{Retirements, Writer};

use crate::live_sessions::{Revision, SessionSelection, SessionSubject};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Staged,
    Refused,
    Preparing,
    Writing,
    Armed,
    AwaitingHooks,
    Claimed,
    Returned,
    Held,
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

enum Origin {
    StandaloneShell,
    Session {
        selection: SessionSelection,
        provider: Revision,
        registration: Registration,
    },
}

/// A dispatch can observe the original terminal taking its permit. Only
/// the publication, after checking the exact recipe, can record that fact.
pub(crate) struct HookReceipt(OnceLock<()>);

impl HookReceipt {
    pub(crate) fn issued(&self) -> bool {
        self.0.get().is_some()
    }
}

enum Permit {
    Independent,
    Consumed,
    Bound(Arc<HookReceipt>),
}

impl Permit {
    fn receipt(&self) -> Option<&Arc<HookReceipt>> {
        match self {
            Self::Bound(receipt) => Some(receipt),
            Self::Independent | Self::Consumed => None,
        }
    }

    fn take(&mut self) -> bool {
        match self {
            Self::Independent => {
                *self = Self::Consumed;
                true
            }
            Self::Consumed => false,
            Self::Bound(receipt) => receipt.0.set(()).is_ok(),
        }
    }
}

pub struct Publication {
    origin: Origin,
    phase: Phase,
    writer: Writer,
    retirements: Retirements,
    recipe: Option<[u8; 32]>,
    direct_pty_reservation: Option<Arc<()>>,
    permit: Permit,
}

/// One terminal dispatch reserved on an armed publication before the writer claim.
pub struct DirectPtyReservation(Arc<()>);

impl Publication {
    /// Standalone shells have their own pane mutation claim and no Office hooks.
    pub fn standalone_shell() -> Self {
        Self::new(Origin::StandaloneShell)
    }

    pub fn for_session(subject: &SessionSubject) -> Self {
        Self::new(Origin::Session {
            selection: subject.select(),
            provider: subject.provider_revision(),
            registration: Registration::new(subject),
        })
    }

    fn new(origin: Origin) -> Self {
        Self {
            origin,
            phase: Phase::Staged,
            writer: Writer::default(),
            retirements: Retirements::default(),
            recipe: None,
            direct_pty_reservation: None,
            permit: Permit::Independent,
        }
    }

    fn selected(&self) -> bool {
        match &self.origin {
            Origin::StandaloneShell => true,
            Origin::Session {
                selection,
                provider,
                ..
            } => selection.current() && (self.permit.receipt().is_none() || provider.current()),
        }
    }

    fn check_selection(&self) -> Result<(), Denial> {
        self.selected().then_some(()).ok_or(Denial::Changed)
    }

    pub fn check_open(&self) -> Result<(), Denial> {
        self.check_phase()?;
        self.check_selection()
    }

    fn check_phase(&self) -> Result<(), Denial> {
        self.retirements.check_open()?;
        match self.phase {
            Phase::Refused => Err(Denial::Refused),
            Phase::Held => Err(Denial::Changed),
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
        self.check_selection()?;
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
        self.check_phase()?;
        if self.phase != Phase::Preparing {
            return Err(Denial::WriterAdmission);
        }
        self.check_binding(bound)?;
        if !current || !self.selected() {
            self.phase = Phase::Refused;
            return Err(Denial::Changed);
        }
        let recipe = self.recipe.ok_or(Denial::WriterAdmission)?;
        self.phase = Phase::Writing;
        Ok(self.writer.admit(recipe))
    }

    /// The adapter observes the current owner. Only this launch's writer can
    /// report the durable commit, including when two recipes are identical.
    pub fn acknowledge(&mut self, current: bool) -> Result<(), Denial> {
        if self.phase != Phase::Writing
            || !current
            || !self.selected()
            || !self.writer.acknowledge()
        {
            self.fail_preparation();
            return Err(Denial::WriterProof);
        }
        self.phase = Phase::Armed;
        Ok(())
    }

    pub fn fail_preparation(&mut self) {
        if self.phase != Phase::Refused {
            self.phase = Phase::Held;
        }
    }

    pub fn check_armed(&self) -> Result<(), Denial> {
        self.check_selection()?;
        (self.phase == Phase::Armed)
            .then_some(())
            .ok_or(Denial::MissingAcknowledgement)
    }

    pub fn claim(&mut self, current: bool) -> Result<(), Denial> {
        if self.permit.receipt().is_some() {
            return Err(Denial::ClaimProof);
        }
        self.claim_writer(current)?;
        self.phase = Phase::Claimed;
        Ok(())
    }

    fn claim_writer(&mut self, current: bool) -> Result<(), Denial> {
        self.check_armed()?;
        if !current || !self.acknowledged_unused() {
            self.phase = Phase::Held;
            return Err(Denial::ClaimProof);
        }
        self.writer.claim();
        Ok(())
    }

    pub fn require_claimed(&self, recipe: [u8; 32]) -> Result<(), Denial> {
        self.check_selection()?;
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
        self.permit.take().then_some(()).ok_or(issued)
    }

    pub fn claimed(&self) -> bool {
        self.phase == Phase::Claimed && self.selected()
    }

    pub fn fenced(&self) -> bool {
        !matches!(self.phase, Phase::Staged | Phase::Refused)
    }

    pub fn returned(&self) -> bool {
        self.phase == Phase::Returned
    }

    pub fn settle(&mut self, returned: bool) {
        if self.permit.receipt().is_none() {
            self.finish(returned);
        }
    }

    pub(crate) fn bind_hook_dispatch(
        &mut self,
        selection: &SessionSelection,
        revision: &Revision,
    ) -> Option<Arc<HookReceipt>> {
        let Origin::Session {
            selection: original,
            provider,
            ..
        } = &self.origin
        else {
            return None;
        };
        if self.check_staged().is_err()
            || self.permit.receipt().is_some()
            || !original.same(selection)
            || !provider.same(revision)
            || !provider.current()
        {
            return None;
        }
        let key = Arc::new(HookReceipt(OnceLock::new()));
        self.permit = Permit::Bound(Arc::clone(&key));
        Some(key)
    }

    pub(crate) fn owns_hook_dispatch(&self, key: &Arc<HookReceipt>) -> bool {
        self.permit
            .receipt()
            .is_some_and(|original| Arc::ptr_eq(original, key))
    }

    /// Consume the durable receipt before notifying listeners. The terminal
    /// cannot consume the execution permit until that notification returns.
    pub(crate) fn claim_hook_dispatch(
        &mut self,
        key: &Arc<HookReceipt>,
        current: bool,
        launches: &LaunchSlots,
        advance_provider: impl FnOnce() -> Revision,
    ) -> Result<(), Denial> {
        if !self.owns_hook_dispatch(key) {
            return Err(Denial::Binding);
        }
        let Origin::Session { registration, .. } = &self.origin else {
            return Err(Denial::Binding);
        };
        let pending = registration.pending(launches)?;
        self.claim_writer(current)?;
        pending.publish();
        let Origin::Session { provider, .. } = &mut self.origin else {
            return Err(Denial::Binding);
        };
        // Only this dispatch follows the fence. A later provider replacement
        // revokes its permit even if the owner and runtime never change.
        *provider = advance_provider();
        self.phase = Phase::AwaitingHooks;
        Ok(())
    }

    pub(crate) fn authorize_hook_dispatch(&mut self, key: &Arc<HookReceipt>) -> bool {
        if self.phase != Phase::AwaitingHooks
            || !self.owns_hook_dispatch(key)
            || self.check_open().is_err()
        {
            return false;
        }
        self.phase = Phase::Claimed;
        true
    }

    pub(crate) fn settle_hook_dispatch(&mut self, key: &Arc<HookReceipt>, returned: bool) {
        if self.owns_hook_dispatch(key) {
            self.finish(returned);
        }
    }

    fn finish(&mut self, returned: bool) {
        self.phase = match self.phase {
            Phase::Staged | Phase::Refused => Phase::Refused,
            Phase::Claimed
                if returned
                    && self.selected()
                    && self.permit.receipt().is_none_or(|receipt| receipt.issued()) =>
            {
                Phase::Returned
            }
            _ => Phase::Held,
        };
    }

    /// A changed execution may still have a durable unclaimed intent.
    pub fn acknowledged_unused(&self) -> bool {
        self.writer.unused() && self.retirements.check_open().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_claim_requires_one_acknowledgement_and_the_original_recipe() {
        let mut publication = Publication::standalone_shell();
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
            publication.reserve_unused().unwrap_err(),
            Denial::UnusedRetirement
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
        let mut one = Publication::standalone_shell();
        let mut two = Publication::standalone_shell();
        for publication in [&mut one, &mut two] {
            publication.prepare([42; 32]).unwrap();
        }
        let first = one.admit_writer(true, true).unwrap();
        let second = two.admit_writer(true, true).unwrap();
        first.committed();
        assert_eq!(two.reserve_unused().unwrap_err(), Denial::UnusedRetirement);
        assert_eq!(
            two.reserve_stopped().unwrap_err(),
            Denial::StoppedRetirement
        );
        assert_eq!(two.acknowledge(true), Err(Denial::WriterProof));
        second.committed();
        assert_eq!(two.acknowledge(true), Err(Denial::WriterProof));
        assert_eq!(two.claim(true), Err(Denial::MissingAcknowledgement));
        one.acknowledge(true).unwrap();
        one.claim(true).unwrap();
    }

    #[test]
    fn direct_pty_uses_the_original_claim_once() {
        let mut publication = Publication::standalone_shell();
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
        let mut original = Publication::standalone_shell();
        let mut other = Publication::standalone_shell();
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
        let mut publication = Publication::standalone_shell();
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
        let refused = publication.reserve_unused().unwrap();
        assert!(publication.reserve_unused().is_err());
        assert!(publication.acknowledged_unused());
        drop(refused);
        publication.reserve_unused().unwrap().committed();
        assert!(!publication.acknowledged_unused());
        assert_eq!(
            publication.reserve_unused().unwrap_err(),
            Denial::UnusedRetirement
        );
        assert_eq!(publication.check_current(true), Err(Denial::RetiredUnused));
    }

    #[test]
    fn stopped_retirement_fences_execution_and_settles_only_the_original_claim() {
        let mut launch = Publication::standalone_shell();
        launch.prepare([7; 32]).unwrap();
        launch.admit_writer(true, true).unwrap().committed();
        launch.acknowledge(true).unwrap();
        assert!(launch.reserve_stopped().is_err());
        launch.claim(true).unwrap();
        let retirement = launch.reserve_stopped().unwrap();
        assert!(launch.require_claimed([7; 32]).is_err());
        assert!(launch.reserve_stopped().is_err());
        assert!(!launch.retired_stopped());
        retirement.committed();
        launch.fail_preparation();
        launch.settle(true);
        assert!(launch.retired_stopped());
        assert_eq!(launch.check_open(), Err(Denial::Stopped));
        assert!(launch.reserve_stopped().is_err());
    }

    #[test]
    fn refusal_before_preparation_never_fences_or_becomes_reusable() {
        let mut publication = Publication::standalone_shell();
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
        let mut queued = Publication::standalone_shell();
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

        let mut writing = Publication::standalone_shell();
        writing.prepare([42; 32]).unwrap();
        let _admission = writing.admit_writer(true, true).unwrap();
        assert_eq!(writing.check_current(false), Err(Denial::Changed));
        writing.fail_preparation();
        assert!(writing.fenced());
        assert_eq!(
            writing.admit_writer(true, false).map(drop),
            Err(Denial::Changed)
        );

        let mut unadmitted = Publication::standalone_shell();
        unadmitted.prepare([42; 32]).unwrap();
        assert_eq!(unadmitted.acknowledge(true), Err(Denial::WriterProof));
        assert!(unadmitted.fenced());
    }
}
