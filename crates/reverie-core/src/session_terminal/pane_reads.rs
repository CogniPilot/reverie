//! Read-only evidence from one original terminal pane.
use super::SessionTerminal;
use crate::terminal_pane::{Liveness, checked_pid};
use std::sync::Arc;

mod screen;
pub(super) use screen::ScreenReads;
pub use screen::{PaneScreenRead, PaneScreenReadStart};

#[derive(Clone, Copy)]
enum ReadScope {
    Quiescent,
    Live,
}

impl ReadScope {
    fn epoch(self, terminal: &SessionTerminal) -> Option<u32> {
        match self {
            Self::Quiescent => terminal.observation_epoch(),
            Self::Live => terminal.live_observation_epoch(),
        }
    }
}

struct ReadFence {
    owner: Arc<()>,
    epoch: u32,
    scope: ReadScope,
    spent: bool,
}

impl ReadFence {
    fn new(terminal: &SessionTerminal, scope: ReadScope) -> Option<Self> {
        Some(Self {
            owner: Arc::clone(terminal.lifecycle.owner()),
            epoch: scope.epoch(terminal)?,
            scope,
            spent: false,
        })
    }

    fn belongs_to(&self, terminal: &SessionTerminal) -> bool {
        Arc::ptr_eq(&self.owner, terminal.lifecycle.owner())
    }

    fn current(&self, terminal: &SessionTerminal) -> bool {
        !self.spent && self.belongs_to(terminal) && self.scope.epoch(terminal) == Some(self.epoch)
    }

    fn settle(&mut self, terminal: &SessionTerminal, transport_current: bool) -> bool {
        let current = transport_current && self.current(terminal);
        self.spent = true;
        current
    }
}

/// Read the original pane for viewer status, without granting an attachment.
pub struct PaneInspection {
    fence: ReadFence,
    pid: i32,
}

/// A read that can report positively ended only for its original pane.
pub struct PaneEndObservation(ReadFence);

/// NoExit includes an unreadable command on an unchanged registration.
/// A Changed result cannot say anything about the new command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneEndResult {
    Changed,
    Ended,
    NoExit,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PaneInspectionResult {
    Responsive,
    Unconfirmed,
    Changed,
}

impl SessionTerminal {
    pub fn begin_pane_inspection(&self, expected_pid: f64) -> Option<PaneInspection> {
        Some(PaneInspection {
            fence: ReadFence::new(self, ReadScope::Quiescent)?,
            pid: checked_pid(expected_pid)?,
        })
    }

    pub fn pane_inspection_current(&self, inspection: &PaneInspection) -> bool {
        inspection.fence.current(self)
    }

    pub fn finish_pane_inspection(
        &self,
        inspection: &mut PaneInspection,
        transport_current: bool,
        pane: Liveness,
    ) -> PaneInspectionResult {
        if !inspection.fence.settle(self, transport_current) {
            return PaneInspectionResult::Changed;
        }
        if pane == Liveness::Live(inspection.pid) {
            PaneInspectionResult::Responsive
        } else {
            PaneInspectionResult::Unconfirmed
        }
    }

    pub fn begin_pane_end_observation(&self) -> Option<PaneEndObservation> {
        ReadFence::new(self, ReadScope::Quiescent).map(PaneEndObservation)
    }

    pub fn pane_end_observation_current(&self, observation: &PaneEndObservation) -> bool {
        observation.0.current(self)
    }

    pub fn finish_pane_end_observation(
        &self,
        observation: &mut PaneEndObservation,
        transport_current: bool,
        pane: Liveness,
    ) -> PaneEndResult {
        if !observation.0.settle(self, transport_current) {
            return PaneEndResult::Changed;
        }
        if pane == Liveness::Dead {
            PaneEndResult::Ended
        } else {
            PaneEndResult::NoExit
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    fn worker() -> SessionTerminal {
        SessionTerminal::new(PanePlacement::Worker, false, false, true)
    }

    #[test]
    fn only_the_original_live_pid_reports_responsive_and_keeps_input_held() {
        let terminal = worker();
        assert!(terminal.begin_pane_inspection(4_294_967_297.).is_none());
        let mut original = terminal.begin_pane_inspection(41.).unwrap();
        assert!(terminal.pane_inspection_current(&original));
        assert_eq!(
            terminal.finish_pane_inspection(&mut original, true, Liveness::Live(41)),
            PaneInspectionResult::Responsive
        );
        assert!(!terminal.pane_inspection_current(&original));
        assert_eq!(
            terminal.finish_pane_inspection(&mut original, true, Liveness::Live(41)),
            PaneInspectionResult::Changed
        );
        let mut replaced = terminal.begin_pane_inspection(41.).unwrap();
        assert_eq!(
            terminal.finish_pane_inspection(&mut replaced, true, Liveness::Live(42)),
            PaneInspectionResult::Unconfirmed
        );
        assert!(terminal.input_held());
    }

    #[test]
    fn another_lifecycle_or_transport_cannot_publish_an_old_read() {
        let mut terminal = worker();
        let mut inspection = terminal.begin_pane_inspection(41.).unwrap();
        let mut observation = terminal.begin_pane_end_observation().unwrap();
        assert_eq!(
            worker().finish_pane_end_observation(&mut observation, true, Liveness::Dead),
            PaneEndResult::Changed
        );
        let mut pending = terminal.begin_pane_end_observation().unwrap();
        assert!(terminal.pane_end_observation_current(&pending));
        let operation = terminal.begin_lifecycle().unwrap();
        assert!(terminal.begin_pane_inspection(41.).is_none());
        assert!(!terminal.pane_inspection_current(&inspection));
        assert!(!terminal.pane_end_observation_current(&pending));
        assert!(terminal.finish_lifecycle(&operation, 1.));
        assert_eq!(
            terminal.finish_pane_inspection(&mut inspection, true, Liveness::Live(41)),
            PaneInspectionResult::Changed
        );
        assert_eq!(
            terminal.finish_pane_end_observation(&mut pending, true, Liveness::Dead),
            PaneEndResult::Changed
        );

        let mut ended = terminal.begin_pane_end_observation().unwrap();
        assert_eq!(
            terminal.finish_pane_end_observation(&mut ended, false, Liveness::Dead),
            PaneEndResult::Changed
        );
        assert_eq!(
            terminal.finish_pane_end_observation(&mut ended, true, Liveness::Dead),
            PaneEndResult::Changed
        );
        let mut unreadable = terminal.begin_pane_end_observation().unwrap();
        assert_eq!(
            terminal.finish_pane_end_observation(&mut unreadable, true, Liveness::Unreadable),
            PaneEndResult::NoExit
        );
        let mut fresh = terminal.begin_pane_end_observation().unwrap();
        assert_eq!(
            terminal.finish_pane_end_observation(&mut fresh, true, Liveness::Dead),
            PaneEndResult::Ended
        );
        assert!(!terminal.pane_end_observation_current(&fresh));
    }
}
