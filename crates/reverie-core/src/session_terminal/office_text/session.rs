use super::{
    OfficeComposerText, OfficeOutcome, OfficeSweep, SweepTicket, office_line, office_outcome_units,
    stranded_composer_target,
};
use crate::{
    session_terminal::SessionTerminal,
    terminal_composer::{body, glyph_verified, turn_running},
};

#[derive(Default)]
pub(in crate::session_terminal) struct OfficeComposerState {
    ledger: OfficeComposerText,
    sweep: OfficeSweep,
}

#[derive(Debug, PartialEq, Eq)]
pub enum OfficeComposerRefusal {
    Busy,
    ComposerText,
}

pub struct OfficeComposerLook {
    pub candidate: Option<Vec<u16>>,
}

impl SessionTerminal {
    pub fn office_composer_wake_refusal(
        &mut self,
        screen: Option<&str>,
        glyph: &str,
        require_empty: bool,
        now: u64,
    ) -> Option<OfficeComposerRefusal> {
        if !glyph_verified(glyph) {
            return require_empty.then_some(OfficeComposerRefusal::Busy);
        }
        let body = screen.and_then(|screen| body(screen, glyph));
        let running = screen.is_some_and(|screen| turn_running(screen, glyph));
        let empty = body.as_deref().map(str::is_empty);
        let ledger = &mut self.office_composer.ledger;
        ledger.observe_body(empty, running, now);
        match (running, require_empty, empty) {
            (true, _, _) | (false, true, None) => Some(OfficeComposerRefusal::Busy),
            (false, true, Some(empty)) if !empty || ledger.holding(now) => {
                Some(OfficeComposerRefusal::ComposerText)
            }
            _ => None,
        }
    }

    pub fn office_composer_resubmit_blocked(&self) -> bool {
        self.input_effect_held()
            || self.capacity_composer_held()
            || self.submit_verification_armed()
    }

    pub fn office_composer_stranded_target(
        &self,
        preferred: Option<&str>,
        screen: &str,
        glyph: &str,
    ) -> Option<String> {
        if self.office_composer_resubmit_blocked() || !glyph_verified(glyph) {
            return None;
        }
        stranded_composer_target(preferred, screen, glyph, &self.office_composer.ledger).ok()
    }

    pub fn note_office_composer_text(
        &mut self,
        text: &[u16],
        seen: bool,
        now: u64,
    ) -> Option<SweepTicket> {
        self.office_composer
            .ledger
            .typed_units(office_line(text), seen, now);
        self.office_composer.sweep.noted();
        self.arm_office_composer_sweep(now)
    }

    pub fn note_office_composer_outcome(
        &mut self,
        text: &[u16],
        submitted: bool,
        now: u64,
    ) -> Option<SweepTicket> {
        let state = &mut self.office_composer;
        let outcome =
            office_outcome_units(&mut state.ledger, &mut state.sweep, text, submitted, now);
        if outcome == OfficeOutcome::Cleared {
            self.cancel_office_composer_sweep();
        }
        self.arm_office_composer_sweep(now)
    }

    pub fn office_composer_count(&mut self, now: u64) -> usize {
        self.office_composer.ledger.count(now)
    }

    fn arm_office_composer_sweep(&mut self, now: u64) -> Option<SweepTicket> {
        let stopped = self.stopped();
        let count = self.office_composer_count(now);
        self.office_composer.sweep.arm(count, stopped)
    }

    pub fn begin_office_composer_sweep(&mut self, id: u32, now: u64) -> Option<OfficeComposerLook> {
        if self.stopped() || !self.office_composer.sweep.begin(id) {
            return None;
        }
        self.office_composer_count(now);
        let candidate = self
            .office_composer
            .ledger
            .latest()
            .filter(|_| !self.office_composer_resubmit_blocked())
            .map(<[u16]>::to_vec);
        Some(OfficeComposerLook { candidate })
    }

    pub fn finish_office_composer_sweep(
        &mut self,
        id: u32,
        attempted: bool,
        now: u64,
    ) -> Option<SweepTicket> {
        if !self.office_composer.sweep.finish(id, attempted) {
            return None;
        }
        self.arm_office_composer_sweep(now)
    }

    pub fn cancel_office_composer_sweep(&mut self) {
        self.office_composer.sweep.cancel();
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
    fn an_unseen_office_line_blocks_a_second_idle_wake_on_this_session() {
        let mut session = terminal();
        assert!(
            session
                .note_office_composer_text(&[u16::from(b'a')], false, 1)
                .is_some()
        );
        assert_eq!(
            session.office_composer_wake_refusal(Some("❯ "), "❯", true, 2),
            Some(OfficeComposerRefusal::ComposerText)
        );
        assert_eq!(
            terminal().office_composer_wake_refusal(Some("❯ "), "❯", true, 2),
            None
        );
        assert_eq!(
            session.office_composer_wake_refusal(None, "❯", true, 2),
            Some(OfficeComposerRefusal::Busy)
        );
        assert_eq!(
            session.office_composer_wake_refusal(Some("❯ a"), "❯", true, 3),
            Some(OfficeComposerRefusal::ComposerText)
        );
        assert_eq!(
            session.office_composer_wake_refusal(Some("❯ "), "❯", true, 4),
            None
        );
        assert_eq!(session.office_composer_count(4), 0);
    }

    #[test]
    fn a_sweep_cannot_take_up_lines_while_the_original_submit_check_is_armed() {
        let mut session = terminal();
        let old = session
            .note_office_composer_text(&[u16::from(b'a')], true, 1)
            .unwrap();
        let verification = session.reserve_submit_verification().unwrap();
        assert!(session.arm_submit_verification(&verification));
        assert!(
            session
                .office_composer_stranded_target(Some("a"), "❯ a", "❯")
                .is_none()
        );
        let blocked = session.begin_office_composer_sweep(old.id, 2).unwrap();
        assert!(blocked.candidate.is_none());
        let next = session
            .finish_office_composer_sweep(old.id, false, 2)
            .unwrap();
        assert!(session.finish_submit_verification(&verification));
        assert!(session.begin_office_composer_sweep(old.id, 3).is_none());
        let look = session.begin_office_composer_sweep(next.id, 3).unwrap();
        assert_eq!(look.candidate, Some(vec![u16::from(b'a')]));
        assert!(
            session
                .note_office_composer_outcome(&[u16::from(b'a')], true, 4)
                .is_none()
        );
        assert!(
            session
                .finish_office_composer_sweep(next.id, true, 4)
                .is_none()
        );
        assert_eq!(session.office_composer_count(4), 0);
    }
}
