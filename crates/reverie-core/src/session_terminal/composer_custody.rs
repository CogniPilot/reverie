//! Process-local custody of a session's composer.
use std::sync::Arc;

use super::{MuxWrite, SessionTerminal};
use crate::terminal_composer::body;

pub struct ComposerHold(Hold);

enum Hold {
    PlanMove(Arc<()>),
    OwnerRecovery(Arc<()>),
}

pub struct CapacityComposerWrite(Arc<()>);

#[derive(Default)]
enum CapacityComposer {
    #[default]
    Empty,
    Writing {
        receipt: Arc<()>,
        retained_unsent: bool,
    },
    Unsent,
}

#[derive(Default)]
pub(super) struct ComposerCustody {
    moves: Vec<Arc<()>>,
    recovery: Option<Arc<()>>,
    capacity: CapacityComposer,
    last_person_input: Option<f64>,
}

impl SessionTerminal {
    pub fn composer_held_by_move(&self) -> bool {
        !self.composer_custody.moves.is_empty()
    }

    pub fn composer_held_for_recovery(&self) -> bool {
        self.composer_custody.recovery.is_some()
    }

    pub fn hold_composer_for_move(&mut self) -> ComposerHold {
        let identity = Arc::new(());
        self.composer_custody.moves.push(Arc::clone(&identity));
        ComposerHold(Hold::PlanMove(identity))
    }

    /// The caller checks persisted stop records before taking local custody.
    pub fn hold_composer_for_recovery(&mut self) -> Option<ComposerHold> {
        if self.composer_held_for_recovery() || self.mux_writing() || self.lifecycle_in_flight() {
            return None;
        }
        let identity = Arc::new(());
        self.composer_custody.recovery = Some(Arc::clone(&identity));
        Some(ComposerHold(Hold::OwnerRecovery(identity)))
    }

    /// Release only the matching hold. Multiple plan moves may overlap.
    pub fn release_composer_hold(&mut self, hold: &ComposerHold) -> bool {
        let custody = &mut self.composer_custody;
        match &hold.0 {
            Hold::PlanMove(identity) => {
                let Some(index) = custody
                    .moves
                    .iter()
                    .position(|live| Arc::ptr_eq(live, identity))
                else {
                    return false;
                };
                custody.moves.swap_remove(index);
                true
            }
            Hold::OwnerRecovery(identity) => {
                if !custody
                    .recovery
                    .as_ref()
                    .is_some_and(|live| Arc::ptr_eq(live, identity))
                {
                    return false;
                }
                custody.recovery = None;
                true
            }
        }
    }

    /// Reject an idle-only wake before spending a screen observation. Only
    /// the wake's own original write and optional Enter may be in flight.
    pub fn composer_wake_blocked(
        &self,
        original: Option<&MuxWrite>,
        enter: Option<&MuxWrite>,
        working: bool,
        worker_pane_ended: bool,
    ) -> bool {
        self.input_effect_held()
            || self.lifecycle_in_flight()
            || self.stopped()
            || working
            || worker_pane_ended
            || self.composer_held_by_move()
            || self.has_other_mux_writes(original, enter)
    }

    pub fn capacity_composer_held(&self) -> bool {
        !matches!(self.composer_custody.capacity, CapacityComposer::Empty)
    }

    pub fn capacity_composer_needs_screen(&self) -> bool {
        matches!(self.composer_custody.capacity, CapacityComposer::Unsent)
    }

    pub fn begin_capacity_composer_write(&mut self) -> Option<CapacityComposerWrite> {
        if self.input_effect_held() {
            return None;
        }
        let retained_unsent = match self.composer_custody.capacity {
            CapacityComposer::Writing { .. } => return None,
            CapacityComposer::Empty => false,
            CapacityComposer::Unsent => true,
        };
        let receipt = Arc::new(());
        self.composer_custody.capacity = CapacityComposer::Writing {
            receipt: Arc::clone(&receipt),
            retained_unsent,
        };
        Some(CapacityComposerWrite(receipt))
    }

    pub fn finish_capacity_composer_write(
        &mut self,
        write: &CapacityComposerWrite,
        sent: bool,
        typed_unsent: bool,
    ) {
        let CapacityComposer::Writing {
            receipt,
            retained_unsent,
        } = &self.composer_custody.capacity
        else {
            return;
        };
        if Arc::ptr_eq(receipt, &write.0) {
            self.composer_custody.capacity = if typed_unsent || (*retained_unsent && !sent) {
                CapacityComposer::Unsent
            } else {
                CapacityComposer::Empty
            };
        }
    }

    /// A positively read empty composer clears stranded capacity text. An
    /// in-flight write remains held even if the screen still looks empty.
    pub fn reconcile_capacity_composer(&mut self, screen: Option<&str>, glyph: &str) -> bool {
        if self.capacity_composer_needs_screen()
            && screen
                .and_then(|screen| body(screen, glyph))
                .is_some_and(|body| body.is_empty())
        {
            self.composer_custody.capacity = CapacityComposer::Empty;
        }
        !self.capacity_composer_held()
    }

    pub fn record_person_input(&mut self, monotonic: f64) {
        if monotonic.is_finite() {
            self.composer_custody.last_person_input = Some(monotonic);
        }
    }

    pub fn person_typed_within(&self, monotonic: f64, limit_ms: f64) -> bool {
        self.composer_custody
            .last_person_input
            .is_some_and(|at| monotonic - at < limit_ms)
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
    fn plan_move_and_owner_recovery_holds_release_only_their_original_slot() {
        let mut session = terminal();
        let mut foreign = terminal();
        let first = session.hold_composer_for_move();
        let second = session.hold_composer_for_move();
        let recovery = session.hold_composer_for_recovery().unwrap();
        assert!(session.hold_composer_for_recovery().is_none());
        assert!(!foreign.release_composer_hold(&first));
        assert!(!foreign.release_composer_hold(&recovery));
        assert!(session.release_composer_hold(&first));
        assert!(!session.release_composer_hold(&first));
        assert!(session.composer_held_by_move());
        assert!(session.release_composer_hold(&recovery));
        let newer = session.hold_composer_for_recovery().unwrap();
        assert!(!session.release_composer_hold(&recovery));
        assert!(session.composer_held_for_recovery());
        assert!(session.release_composer_hold(&second));
        assert!(!session.composer_held_by_move());
        assert!(session.release_composer_hold(&newer));
    }

    #[test]
    fn own_wake_ticket_does_not_exempt_a_foreign_write_from_busy_or_recovery() {
        let mut session = terminal();
        let operation = session.begin_lifecycle().unwrap();
        assert!(session.composer_wake_blocked(None, None, false, false));
        assert!(session.hold_composer_for_recovery().is_none());
        assert!(session.finish_lifecycle(&operation, 1.));
        let original = session.begin_mux_write();
        assert!(!session.composer_wake_blocked(Some(&original), None, false, false));
        let enter = session.begin_mux_write();
        assert!(session.hold_composer_for_recovery().is_none());
        assert!(session.composer_wake_blocked(Some(&original), None, false, false));
        assert!(!session.composer_wake_blocked(Some(&original), Some(&enter), false, false));
        let held = session.hold_composer_for_move();
        assert!(session.composer_wake_blocked(Some(&original), Some(&enter), false, false));
        assert!(session.release_composer_hold(&held));
        session.finish_mux_write(&original);
        session.finish_mux_write(&enter);
        assert!(session.hold_composer_for_recovery().is_some());
    }

    #[test]
    fn stranded_text_survives_a_refused_retry_and_only_a_current_write_or_empty_screen_can_clear_it()
     {
        let mut session = terminal();
        let original = session.begin_capacity_composer_write().unwrap();
        let foreign = terminal().begin_capacity_composer_write().unwrap();
        assert!(session.begin_capacity_composer_write().is_none());
        assert!(!session.reconcile_capacity_composer(Some("❯ "), "❯"));
        session.finish_capacity_composer_write(&original, false, true);
        assert!(session.capacity_composer_needs_screen());
        assert!(!session.reconcile_capacity_composer(None, "❯"));
        assert!(!session.reconcile_capacity_composer(Some("❯ continue"), "❯"));
        let retry = session.begin_capacity_composer_write().unwrap();
        session.finish_capacity_composer_write(&original, true, false);
        session.finish_capacity_composer_write(&foreign, true, false);
        assert!(session.capacity_composer_held());
        assert!(!session.capacity_composer_needs_screen());
        session.finish_capacity_composer_write(&retry, false, false);
        assert!(session.capacity_composer_needs_screen());
        assert!(session.reconcile_capacity_composer(Some("❯ "), "❯"));
        assert!(!session.capacity_composer_held());
    }

    #[test]
    fn recent_person_input_is_per_session_and_driven_by_monotonic_time() {
        let mut session = terminal();
        assert!(!session.person_typed_within(90., 100.));
        session.record_person_input(90.);
        assert!(session.person_typed_within(189., 100.));
        assert!(!session.person_typed_within(190., 100.));
        assert!(!terminal().person_typed_within(90., 100.));
        session.record_person_input(f64::INFINITY);
        assert!(!session.person_typed_within(190., 100.));
    }
}
