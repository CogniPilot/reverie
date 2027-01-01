//! Select an initial terminal launch or recovery using the live session state.

use super::{PanePlacement, SessionTerminal, TransportCapture};
use std::sync::Arc;

/// Stable across client replacement, unlike a transport reservation.
pub(crate) struct LaunchOwner(Arc<()>);

impl LaunchOwner {
    pub(crate) fn new(terminal: &SessionTerminal) -> Self {
        Self(Arc::clone(terminal.lifecycle.owner()))
    }

    pub(crate) fn owns(&self, terminal: &SessionTerminal) -> bool {
        Arc::ptr_eq(&self.0, terminal.lifecycle.owner())
    }
}

/// A direct launch must find the same empty terminal after persisting intent.
/// This observation cannot authorize a launch or replace its one-use permit.
pub struct DirectPtyVacancy(TransportCapture);

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum SessionStartKind {
    Interactive,
    Shell,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionLaunchRoute {
    Mux,
    Direct,
    RetainedPane,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionStartRefusal {
    Changed,
    BoxedMuxRequired,
    LocalMuxRequired,
    Closing,
    OwnerStopHeld,
    RespawnBlocked,
    Running,
}

#[cfg_attr(test, derive(Default))]
pub struct SessionStartObservation {
    pub admitted: bool,
    pub mux_available: bool,
    pub pane: bool,
    pub client: bool,
    pub owner_stop: bool,
    pub boxed_continuation: bool,
    pub resource_replacement: bool,
}

impl SessionTerminal {
    pub fn direct_pty_vacancy(&self) -> Option<DirectPtyVacancy> {
        self.lifecycle
            .direct_slot_available()
            .then(|| DirectPtyVacancy(self.capture_transport()))
    }

    pub fn direct_pty_vacancy_current(&self, original: &DirectPtyVacancy) -> bool {
        self.lifecycle.direct_slot_available() && self.capture_current(&original.0)
    }

    pub(crate) fn workspace_launch_ready(
        &self,
        original: &TransportCapture,
        route: SessionLaunchRoute,
        kind: SessionStartKind,
    ) -> bool {
        self.lifecycle.workspace_launch_ready(original, route, kind)
    }

    pub fn session_start_route(
        &self,
        kind: SessionStartKind,
        observation: &SessionStartObservation,
    ) -> Result<SessionLaunchRoute, SessionStartRefusal> {
        use SessionStartRefusal::{BoxedMuxRequired, Changed, Closing, LocalMuxRequired, Running};
        let interactive = kind == SessionStartKind::Interactive;
        let mux = self.uses_mux() && observation.mux_available;
        let missing_boxed_mux = observation.boxed_continuation && !mux;
        if interactive && missing_boxed_mux {
            return Err(BoxedMuxRequired);
        }
        if !observation.admitted || self.stopped() {
            return Err(Changed);
        }
        if missing_boxed_mux {
            return Err(BoxedMuxRequired);
        }
        if observation.resource_replacement
            && (!mux
                || matches!(
                    self.placement,
                    PanePlacement::Remote | PanePlacement::Docker
                ))
        {
            return Err(LocalMuxRequired);
        }
        if !interactive && observation.client {
            return Err(Running);
        }
        if self.closing() {
            return Err(Closing);
        }
        if interactive {
            self.admit_interactive_start(observation, mux && observation.pane)?;
        }
        if self.uses_mux() && !mux {
            return Err(Changed);
        }
        if observation.client {
            Ok(SessionLaunchRoute::RetainedPane)
        } else if mux {
            Ok(SessionLaunchRoute::Mux)
        } else {
            Ok(SessionLaunchRoute::Direct)
        }
    }

    fn admit_interactive_start(
        &self,
        observation: &SessionStartObservation,
        has_pane: bool,
    ) -> Result<(), SessionStartRefusal> {
        if observation.owner_stop && (!has_pane || observation.client) {
            return Err(SessionStartRefusal::OwnerStopHeld);
        }
        if self.respawn_blocked() {
            return Err(SessionStartRefusal::RespawnBlocked);
        }
        if observation.client && (!self.can_observe_exit(has_pane) || self.lifecycle_in_flight()) {
            return Err(SessionStartRefusal::Running);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::TerminalClientKind;

    #[test]
    fn a_direct_launch_cannot_follow_even_a_short_lived_client() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let other = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let vacancy = terminal.direct_pty_vacancy().unwrap();
        assert!(terminal.direct_pty_vacancy_current(&vacancy));
        assert!(!other.direct_pty_vacancy_current(&vacancy));
        terminal.bind_client(TerminalClientKind::Shell);
        assert!(terminal.direct_pty_vacancy().is_none());
        terminal.clear_client();
        assert!(!terminal.direct_pty_vacancy_current(&vacancy));
        let fresh = terminal.direct_pty_vacancy().unwrap();
        assert!(terminal.direct_pty_vacancy_current(&fresh));
    }

    #[test]
    fn a_new_pane_operation_retires_the_empty_direct_slot() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let vacancy = terminal.direct_pty_vacancy().unwrap();
        let pane = terminal.begin_lifecycle().unwrap();
        assert!(terminal.direct_pty_vacancy().is_none());
        assert!(!terminal.direct_pty_vacancy_current(&vacancy));
        assert!(terminal.finish_lifecycle(&pane, 1.0));
        assert!(!terminal.direct_pty_vacancy_current(&vacancy));
        assert!(terminal.direct_pty_vacancy().is_some());
    }

    fn observation() -> SessionStartObservation {
        SessionStartObservation {
            admitted: true,
            mux_available: true,
            pane: true,
            client: false,
            owner_stop: false,
            boxed_continuation: false,
            resource_replacement: false,
        }
    }

    #[test]
    fn a_retained_client_only_recovers_through_its_local_pane() {
        let mut local = SessionTerminal::test_mux();
        let boxed = SessionTerminal::with_routing(
            PanePlacement::Docker,
            false,
            true,
            false,
            crate::session_terminal::PaneRouting::Mux,
        );
        let existing = SessionStartObservation {
            client: true,
            ..observation()
        };
        assert_eq!(
            local.session_start_route(SessionStartKind::Interactive, &existing),
            Ok(SessionLaunchRoute::RetainedPane)
        );
        for terminal in [&local, &boxed] {
            assert_eq!(
                terminal.session_start_route(SessionStartKind::Shell, &existing),
                Err(SessionStartRefusal::Running)
            );
        }
        assert_eq!(
            boxed.session_start_route(SessionStartKind::Interactive, &existing),
            Err(SessionStartRefusal::Running)
        );
        assert!(local.begin_lifecycle().is_some());
        assert_eq!(
            local.session_start_route(SessionStartKind::Interactive, &existing),
            Err(SessionStartRefusal::Running)
        );
    }

    #[test]
    fn a_held_start_only_enters_mux_inspection_for_an_existing_pane() {
        let terminal = SessionTerminal::test_mux();
        let mut observed = SessionStartObservation {
            owner_stop: true,
            ..observation()
        };
        assert_eq!(
            terminal.session_start_route(SessionStartKind::Interactive, &observed),
            Ok(SessionLaunchRoute::Mux)
        );
        observed.mux_available = false;
        assert_eq!(
            terminal.session_start_route(SessionStartKind::Interactive, &observed),
            Err(SessionStartRefusal::OwnerStopHeld)
        );
        observed.owner_stop = false;
        observed.resource_replacement = true;
        assert_eq!(
            terminal.session_start_route(SessionStartKind::Interactive, &observed),
            Err(SessionStartRefusal::LocalMuxRequired)
        );
        observed.resource_replacement = false;
        assert_eq!(
            terminal.session_start_route(SessionStartKind::Shell, &observed),
            Err(SessionStartRefusal::Changed)
        );
        let direct = SessionTerminal::new(PanePlacement::Local, false, false, false);
        for current in [observed, observation()] {
            assert_eq!(
                direct.session_start_route(SessionStartKind::Shell, &current),
                Ok(SessionLaunchRoute::Direct)
            );
        }
    }
}
