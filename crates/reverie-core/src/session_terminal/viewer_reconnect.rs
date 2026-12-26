//! Reconnect a disposable worker viewer to one confirmed outer pane.
use super::{PaneOperation, PanePlacement, SessionTerminal, ViewerProbe, ViewerProbeMode};
use crate::terminal_pane::{Liveness, checked_pid};

pub struct ViewerReconnect {
    operation: PaneOperation,
    epoch: u32,
    requires_registration: bool,
    stage: Stage,
}

#[derive(Clone, Copy)]
enum Stage {
    Reading,
    Respawning,
    Selected(i32),
    Attaching(i32),
    Finished,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ViewerReconnectAction {
    AttachCurrent,
    RespawnEnded,
}

impl SessionTerminal {
    pub fn begin_viewer_reconnect(
        &mut self,
        operation: &PaneOperation,
        requires_registration: bool,
    ) -> Option<ViewerReconnect> {
        let epoch = self.epoch?;
        if self.placement != PanePlacement::Worker
            || !self.lifecycle.claim_mux_activation(operation)
        {
            return None;
        }
        self.hold_viewer();
        Some(ViewerReconnect {
            operation: operation.clone(),
            epoch,
            requires_registration,
            stage: Stage::Reading,
        })
    }

    pub fn observe_viewer_reconnect(
        &self,
        reconnect: &mut ViewerReconnect,
        pane: Liveness,
    ) -> Option<ViewerReconnectAction> {
        if !self.viewer_reconnect_current(reconnect) || !matches!(reconnect.stage, Stage::Reading) {
            return None;
        }
        let (stage, action) = match pane {
            Liveness::Live(pid) if pid > 0 => (
                Stage::Selected(pid),
                Some(ViewerReconnectAction::AttachCurrent),
            ),
            Liveness::Dead => (Stage::Respawning, Some(ViewerReconnectAction::RespawnEnded)),
            _ => (Stage::Finished, None),
        };
        reconnect.stage = stage;
        action
    }

    pub fn acknowledge_viewer_respawn(
        &self,
        reconnect: &mut ViewerReconnect,
        returned_pid: Option<f64>,
    ) -> bool {
        if !self.viewer_reconnect_current(reconnect)
            || !matches!(reconnect.stage, Stage::Respawning)
        {
            return false;
        }
        let selected = returned_pid.and_then(checked_pid);
        reconnect.stage = selected.map_or(Stage::Finished, Stage::Selected);
        selected.is_some()
    }

    pub fn claim_viewer_reconnect_attachment(
        &self,
        reconnect: &mut ViewerReconnect,
        registered_pid: Option<f64>,
    ) -> bool {
        if !self.viewer_reconnect_current(reconnect) {
            return false;
        }
        let Stage::Selected(pid) = reconnect.stage else {
            return false;
        };
        if reconnect.requires_registration && registered_pid.and_then(checked_pid) != Some(pid) {
            reconnect.stage = Stage::Finished;
            return false;
        }
        reconnect.stage = Stage::Attaching(pid);
        true
    }

    pub fn finish_viewer_reconnect_attachment(
        &self,
        reconnect: &mut ViewerReconnect,
        mode: ViewerProbeMode,
        now: f64,
    ) -> Option<ViewerProbe> {
        if !self.viewer_reconnect_current(reconnect) {
            return None;
        }
        let Stage::Attaching(pid) = std::mem::replace(&mut reconnect.stage, Stage::Finished) else {
            return None;
        };
        self.begin_viewer_probe(&reconnect.operation, f64::from(pid), mode, now)
    }

    fn viewer_reconnect_current(&self, reconnect: &ViewerReconnect) -> bool {
        self.epoch == Some(reconnect.epoch)
            && self.lifecycle_current(&reconnect.operation)
            && self.input_held()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> (SessionTerminal, PaneOperation) {
        let mut terminal = SessionTerminal::new(PanePlacement::Worker, false, false, false);
        let operation = terminal.begin_lifecycle().unwrap();
        (terminal, operation)
    }

    fn repair() -> ViewerProbeMode {
        ViewerProbeMode::Repair {
            composer: Vec::new(),
        }
    }

    #[test]
    fn live_pane_skips_respawn_and_only_original_pid_can_be_observed() {
        let (mut terminal, operation) = worker();
        let mut reconnect = terminal.begin_viewer_reconnect(&operation, true).unwrap();
        assert!(terminal.input_held());
        assert!(terminal.begin_viewer_reconnect(&operation, true).is_none());
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut reconnect, Liveness::Live(41)),
            Some(ViewerReconnectAction::AttachCurrent)
        );
        assert!(!terminal.acknowledge_viewer_respawn(&mut reconnect, Some(42.)));
        assert!(terminal.claim_viewer_reconnect_attachment(&mut reconnect, Some(41.)));
        assert!(!terminal.claim_viewer_reconnect_attachment(&mut reconnect, Some(41.)));
        let probe = terminal
            .finish_viewer_reconnect_attachment(&mut reconnect, repair(), 1.)
            .unwrap();
        assert!(terminal.viewer_probe_can_read(&probe, Some(41.), 1.));
        assert!(!terminal.viewer_probe_can_read(&probe, Some(42.), 1.));
        assert!(
            terminal
                .finish_viewer_reconnect_attachment(&mut reconnect, repair(), 1.)
                .is_none()
        );
    }

    #[test]
    fn ended_pane_needs_one_respawn_and_its_exact_replacement_registration() {
        let (mut terminal, operation) = worker();
        let mut reconnect = terminal.begin_viewer_reconnect(&operation, true).unwrap();
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut reconnect, Liveness::Dead),
            Some(ViewerReconnectAction::RespawnEnded)
        );
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut reconnect, Liveness::Dead),
            None
        );
        assert!(terminal.acknowledge_viewer_respawn(&mut reconnect, Some(42.)));
        assert!(!terminal.acknowledge_viewer_respawn(&mut reconnect, Some(43.)));
        assert!(!terminal.claim_viewer_reconnect_attachment(&mut reconnect, Some(41.)));
        assert!(!terminal.claim_viewer_reconnect_attachment(&mut reconnect, Some(42.)));
        assert!(terminal.input_held());
    }

    #[test]
    fn ambiguous_or_retired_read_never_authorizes_attachment_or_respawn() {
        let (mut terminal, operation) = worker();
        let (mut foreign, _) = worker();
        let mut reconnect = terminal.begin_viewer_reconnect(&operation, false).unwrap();
        foreign.hold_viewer();
        assert_eq!(
            foreign.observe_viewer_reconnect(&mut reconnect, Liveness::Dead),
            None
        );
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut reconnect, Liveness::Ambiguous),
            None
        );
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut reconnect, Liveness::Dead),
            None
        );
        assert!(terminal.finish_lifecycle(&operation, 1.));
        let fresh = terminal.begin_lifecycle().unwrap();
        let mut older = terminal.begin_viewer_reconnect(&fresh, false).unwrap();
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut older, Liveness::Dead),
            Some(ViewerReconnectAction::RespawnEnded)
        );
        assert!(terminal.finish_lifecycle(&fresh, 2.));
        let latest = terminal.begin_lifecycle().unwrap();
        assert!(!terminal.acknowledge_viewer_respawn(&mut older, Some(42.)));
        let mut latest = terminal.begin_viewer_reconnect(&latest, false).unwrap();
        assert_eq!(
            terminal.observe_viewer_reconnect(&mut latest, Liveness::Dead),
            Some(ViewerReconnectAction::RespawnEnded)
        );
        assert!(!terminal.acknowledge_viewer_respawn(&mut latest, Some(4_294_967_297.)));
        assert!(!terminal.acknowledge_viewer_respawn(&mut latest, Some(42.)));
    }
}
