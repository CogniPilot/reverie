//! The one composer verification allowed to act for an Office session.
use std::sync::Arc;

use super::SessionTerminal;

pub struct SubmitVerification(Arc<()>);

pub(super) struct SubmitSlot {
    receipt: Arc<()>,
    epoch: u32,
    armed: bool,
}

impl SessionTerminal {
    fn submit_verification_epoch(&self) -> Option<u32> {
        if self.input_effect_held() {
            return None;
        }
        self.live_observation_epoch()
    }

    /// Reserve before the old verifier's cancellation callback can reenter.
    pub fn reserve_submit_verification(&mut self) -> Option<SubmitVerification> {
        let epoch = self.submit_verification_epoch()?;
        let receipt = Arc::new(());
        self.submit_verification = Some(SubmitSlot {
            receipt: Arc::clone(&receipt),
            epoch,
            armed: false,
        });
        Some(SubmitVerification(receipt))
    }

    pub fn submit_verification_current(&self, verification: &SubmitVerification) -> bool {
        self.submit_verification.as_ref().is_some_and(|slot| {
            Arc::ptr_eq(&verification.0, &slot.receipt)
                && self.submit_verification_epoch() == Some(slot.epoch)
        })
    }

    pub fn arm_submit_verification(&mut self, verification: &SubmitVerification) -> bool {
        if !self.submit_verification_current(verification) {
            return false;
        }
        self.submit_verification
            .as_mut()
            .is_some_and(|slot| !std::mem::replace(&mut slot.armed, true))
    }

    pub fn submit_verification_armed(&self) -> bool {
        self.submit_verification
            .as_ref()
            .is_some_and(|slot| slot.armed && self.submit_verification_epoch() == Some(slot.epoch))
    }

    /// Release only this slot, even if its underlying pane or viewer changed.
    /// The caller checks current input custody separately before reporting an outcome.
    pub fn finish_submit_verification(&mut self, verification: &SubmitVerification) -> bool {
        if !self
            .submit_verification
            .as_ref()
            .is_some_and(|slot| Arc::ptr_eq(&verification.0, &slot.receipt))
        {
            return false;
        }
        self.submit_verification = None;
        true
    }

    pub fn discard_submit_verification(&mut self) {
        self.submit_verification = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    fn terminal() -> SessionTerminal {
        SessionTerminal::new(PanePlacement::Worker, false, false, false)
    }

    #[test]
    fn a_reentrant_replacement_prevents_the_old_arm_and_completion() {
        let mut session = terminal();
        let first = session.reserve_submit_verification().unwrap();
        assert!(session.arm_submit_verification(&first));
        assert!(session.submit_verification_armed());

        let second = session.reserve_submit_verification().unwrap();
        let reentrant = session.reserve_submit_verification().unwrap();
        assert!(!session.submit_verification_armed());
        assert!(!session.finish_submit_verification(&first));
        assert!(!session.arm_submit_verification(&second));
        assert!(session.arm_submit_verification(&reentrant));
        assert!(!session.arm_submit_verification(&reentrant));
        assert!(!session.finish_submit_verification(&second));
        assert!(session.submit_verification_armed());
        assert!(session.finish_submit_verification(&reentrant));
        assert!(!session.finish_submit_verification(&reentrant));
        assert!(!session.submit_verification_armed());
    }

    #[test]
    fn only_this_session_and_lifecycle_may_continue_verification() {
        let mut session = terminal();
        let mut foreign = terminal();
        let original = session.reserve_submit_verification().unwrap();
        assert!(!foreign.arm_submit_verification(&original));
        assert!(!foreign.finish_submit_verification(&original));
        assert!(session.arm_submit_verification(&original));
        let operation = session.begin_lifecycle().unwrap();
        assert!(session.finish_lifecycle(&operation, 1.));
        assert!(!session.submit_verification_current(&original));
        assert!(!session.submit_verification_armed());
        let replacement = session.reserve_submit_verification().unwrap();
        assert!(session.arm_submit_verification(&replacement));
        assert!(!session.finish_submit_verification(&original));
        session.discard_submit_verification();
        assert!(!session.submit_verification_current(&replacement));
    }

    #[test]
    fn viewer_or_owner_recovery_holds_deny_a_verification() {
        let mut session = terminal();
        let original = session.reserve_submit_verification().unwrap();
        assert!(session.arm_submit_verification(&original));
        let hold = session.hold_composer_for_recovery().unwrap();
        assert!(!session.submit_verification_current(&original));
        assert!(!session.submit_verification_armed());
        assert!(session.reserve_submit_verification().is_none());
        assert!(session.finish_submit_verification(&original));
        assert!(session.release_composer_hold(&hold));
        session.hold_viewer();
        assert!(session.reserve_submit_verification().is_none());
    }
}
