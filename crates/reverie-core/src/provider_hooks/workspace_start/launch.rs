//! Bind workspace preparation and dispatch to the original terminal.

use super::{Authority, Completion, Delivery, WorkspaceStart};
use crate::{
    live_sessions::effects::{Driver, Sequence, Turn},
    session_terminal::{
        SessionTerminal, TransportCapture,
        startup::{
            SessionLaunchRoute, SessionStartKind, SessionStartObservation, SessionStartRefusal,
        },
    },
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceLaunchEffect {
    Prepare,
    Mux,
    Direct,
    RetainedPane,
    Complete,
}

pub(super) struct WorkspaceLaunch {
    route: SessionLaunchRoute,
    transport: TransportCapture,
    sequence: Sequence<WorkspaceLaunchEffect>,
}

impl WorkspaceLaunch {
    pub(super) fn retained_pane(&self) -> bool {
        self.route == SessionLaunchRoute::RetainedPane
    }

    pub(super) fn preparing(&self) -> bool {
        matches!(
            self.sequence.next(),
            Some(WorkspaceLaunchEffect::Mux | WorkspaceLaunchEffect::Direct)
        )
    }

    pub(super) fn transport_current(&self, terminal: &SessionTerminal) -> bool {
        terminal.capture_current(&self.transport)
    }
}

impl WorkspaceStart {
    fn kind(&self) -> SessionStartKind {
        if self.preparation.is_some() {
            SessionStartKind::Interactive
        } else {
            SessionStartKind::Shell
        }
    }

    fn launch_current(
        &self,
        authority: &Authority,
        effect: WorkspaceLaunchEffect,
        terminal: &SessionTerminal,
        observed: Option<&SessionStartObservation>,
    ) -> Result<bool, SessionStartRefusal> {
        use WorkspaceLaunchEffect::{Complete, Direct, Mux, Prepare, RetainedPane};
        let Some(launch) = &self.launch else {
            return Ok(false);
        };
        if !authority.terminal.owns(terminal)
            || !matches!(*self.key.completion(), Completion::Launching)
        {
            return Ok(false);
        }
        // Dispatch can legitimately install a client or restart the retained pane.
        // Only the original terminal and selection may finish that dispatch.
        let selected = match effect {
            Complete => {
                return Ok(authority.workspace_start_current(self, false)
                    && terminal.workspace_launch_ready(
                        &launch.transport,
                        launch.route,
                        self.kind(),
                    ));
            }
            Mux | Direct => self.preparation_current(authority),
            Prepare | RetainedPane => self.may_prepare(authority),
        };
        let Some(observed) = observed else {
            return Ok(false);
        };
        Ok(selected
            && launch.transport_current(terminal)
            && terminal.session_start_route(self.kind(), observed)? == launch.route)
    }
}

impl Authority {
    pub fn reserve_workspace_launch(
        &self,
        start: &mut WorkspaceStart,
        terminal: &SessionTerminal,
        observed: &SessionStartObservation,
    ) -> Result<Driver<WorkspaceLaunchEffect>, SessionStartRefusal> {
        use SessionStartRefusal::Changed;
        use WorkspaceLaunchEffect::{Complete, Direct, Mux, Prepare, RetainedPane};
        if start.launch.is_some() || !start.may_prepare(self) || !self.terminal.owns(terminal) {
            return Err(Changed);
        }
        let kind = start.kind();
        let route = terminal.session_start_route(kind, observed)?;
        let effects: &[_] = match (route, kind) {
            (SessionLaunchRoute::Mux, SessionStartKind::Interactive) => &[Prepare, Mux, Complete],
            (SessionLaunchRoute::Direct, SessionStartKind::Interactive) => {
                &[Prepare, Direct, Complete]
            }
            (SessionLaunchRoute::Mux, SessionStartKind::Shell) => &[Mux, Complete],
            (SessionLaunchRoute::Direct, SessionStartKind::Shell) => &[Direct, Complete],
            (SessionLaunchRoute::RetainedPane, SessionStartKind::Interactive) => {
                &[RetainedPane, Complete]
            }
            (SessionLaunchRoute::RetainedPane, SessionStartKind::Shell) => return Err(Changed),
        };
        let mut sequence = Sequence::new(Arc::from(effects));
        let driver = sequence.reserve_driver().ok_or(Changed)?;
        start.launch = Some(WorkspaceLaunch {
            route,
            transport: terminal.capture_transport(),
            sequence,
        });
        Ok(driver)
    }

    pub fn authorize_workspace_launch(
        &self,
        start: &mut WorkspaceStart,
        turn: &Turn<WorkspaceLaunchEffect>,
        terminal: &SessionTerminal,
        observed: Option<&SessionStartObservation>,
    ) -> Result<bool, SessionStartRefusal> {
        let current = start.launch_current(self, turn.effect(), terminal, observed);
        let Some(launch) = &mut start.launch else {
            return Ok(false);
        };
        // Consume a denied turn even when the new observation gives a specific refusal.
        if !launch.sequence.owns_next(turn) {
            return Ok(false);
        }
        let authorized = launch.sequence.authorize(turn, current == Ok(true));
        if !authorized {
            start.key.delivery.get_or_init(|| Delivery::Refused);
        } else if turn.effect() == WorkspaceLaunchEffect::Complete {
            return Ok(start
                .key
                .delivery
                .set(Delivery::Installed(terminal.binding()))
                .is_ok());
        }
        current?;
        Ok(authorized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        live_sessions::SessionSubject,
        provider_hooks::{WorkspaceStartStep, test_terminal},
        session_terminal::TerminalClientKind,
    };

    fn direct() -> SessionStartObservation {
        SessionStartObservation {
            admitted: true,
            ..Default::default()
        }
    }

    fn mux() -> SessionStartObservation {
        SessionStartObservation {
            mux_available: true,
            pane: true,
            ..direct()
        }
    }

    fn authority(terminal: &SessionTerminal) -> Authority {
        Authority::for_terminal(&SessionSubject::fixture(), terminal)
    }

    impl Authority {
        pub(crate) fn preparing_start(&mut self, terminal: &SessionTerminal) -> WorkspaceStart {
            let mut start = self.begin_workspace_start(true).unwrap();
            let driver = self
                .reserve_workspace_launch(&mut start, terminal, &direct())
                .unwrap();
            let prepare = driver.take_turns().unwrap().next().unwrap();
            assert_eq!(prepare.effect(), WorkspaceLaunchEffect::Prepare);
            assert!(
                self.authorize_workspace_launch(&mut start, &prepare, terminal, Some(&direct()))
                    .unwrap()
            );
            start
        }
    }

    #[test]
    fn a_changed_transport_cannot_continue_through_the_original_launch_plan() {
        let terminal = SessionTerminal::test_mux();
        let mut office = authority(&terminal);
        let mut start = office.begin_workspace_start(true).unwrap();
        let driver = office
            .reserve_workspace_launch(&mut start, &terminal, &mux())
            .unwrap();
        assert!(
            office
                .reserve_workspace_launch(&mut start, &terminal, &direct())
                .is_err()
        );
        assert!(office.reserve_workspace_preparation(&mut start).is_none());
        let mut turns = driver.take_turns().unwrap();
        let prepare = turns.next().unwrap();
        let dispatch = turns.next().unwrap();
        let complete = turns.next().unwrap();
        assert!(
            office
                .authorize_workspace_launch(&mut start, &prepare, &terminal, Some(&mux()))
                .unwrap()
        );
        let preparation = office.reserve_workspace_preparation(&mut start).unwrap();
        for turn in preparation.take_turns().unwrap() {
            assert!(office.authorize_workspace_preparation(&mut start, &turn, &terminal, true));
        }
        assert_eq!(
            office.authorize_workspace_launch(&mut start, &dispatch, &terminal, Some(&direct())),
            Err(SessionStartRefusal::Changed)
        );
        assert!(
            !office
                .authorize_workspace_launch(&mut start, &dispatch, &terminal, Some(&mux()))
                .unwrap()
        );
        assert!(
            !office
                .authorize_workspace_launch(&mut start, &complete, &terminal, None)
                .unwrap()
        );
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, None, None)
                .0,
            WorkspaceStartStep::Changed
        );
    }

    #[test]
    fn preparation_stops_after_an_intervening_client_even_if_the_terminal_is_empty_again() {
        let mut terminal = test_terminal();
        let mut office = authority(&terminal);
        let mut start = office.preparing_start(&terminal);
        let mut turns = office
            .reserve_workspace_preparation(&mut start)
            .unwrap()
            .take_turns()
            .unwrap();
        assert!(office.authorize_workspace_preparation(
            &mut start,
            &turns.next().unwrap(),
            &terminal,
            true
        ));
        terminal.bind_client(TerminalClientKind::Shell);
        terminal.clear_client();
        assert!(!office.authorize_workspace_preparation(
            &mut start,
            &turns.next().unwrap(),
            &terminal,
            true
        ));
        assert!(!start.preparation_current(&office));
    }

    #[test]
    fn stale_or_foreign_terminals_and_refused_observations_consume_the_dispatch_turn() {
        for change in ["client", "pane", "foreign", "admission"] {
            let mut terminal = test_terminal();
            let other = test_terminal();
            let mut office = authority(&terminal);
            let mut start = office.begin_workspace_start(false).unwrap();
            assert!(
                office
                    .reserve_workspace_launch(&mut start, &other, &direct())
                    .is_err()
            );
            let driver = office
                .reserve_workspace_launch(&mut start, &terminal, &direct())
                .unwrap();
            let dispatch = driver.take_turns().unwrap().next().unwrap();
            let mut observed = direct();
            match change {
                "client" => {
                    terminal.bind_client(TerminalClientKind::Shell);
                    terminal.clear_client();
                }
                "pane" => {
                    let operation = terminal.begin_session_lifecycle(&office.subject).unwrap();
                    assert!(terminal.finish_lifecycle(&operation, 1.0));
                }
                "admission" => observed.admitted = false,
                _ => {}
            }
            let target = if change == "foreign" {
                &other
            } else {
                &terminal
            };
            let result =
                office.authorize_workspace_launch(&mut start, &dispatch, target, Some(&observed));
            if change == "admission" {
                assert_eq!(result, Err(SessionStartRefusal::Changed));
            } else {
                assert_eq!(result, Ok(false));
            }
            assert!(
                !office
                    .authorize_workspace_launch(&mut start, &dispatch, &terminal, Some(&direct()))
                    .unwrap()
            );
        }
    }

    #[test]
    fn shell_launch_must_finish_its_original_native_sequence_before_settlement() {
        let mut terminal = test_terminal();
        let mut office = authority(&terminal);
        let mut start = office.begin_workspace_start(false).unwrap();
        let driver = office
            .reserve_workspace_launch(&mut start, &terminal, &direct())
            .unwrap();
        let mut turns = driver.take_turns().unwrap();
        let dispatch = turns.next().unwrap();
        let complete = turns.next().unwrap();
        assert!(turns.next().is_none());
        assert!(
            office
                .authorize_workspace_launch(&mut start, &dispatch, &terminal, Some(&direct()))
                .unwrap()
        );
        terminal.bind_client(TerminalClientKind::Shell);
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, None, None)
                .0,
            WorkspaceStartStep::Changed
        );
        assert!(
            office
                .authorize_workspace_launch(&mut start, &complete, &terminal, None)
                .unwrap()
        );
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, None, None)
                .0,
            WorkspaceStartStep::Complete
        );
        assert!(
            !office
                .authorize_workspace_launch(&mut start, &complete, &terminal, None)
                .unwrap()
        );
    }

    #[test]
    fn the_dispatch_and_final_hook_settlement_must_share_the_original_shell() {
        for replace_before_delivery in [true, false] {
            let mut terminal = test_terminal();
            let mut office = authority(&terminal);
            let mut start = office.begin_workspace_start(false).unwrap();
            let driver = office
                .reserve_workspace_launch(&mut start, &terminal, &direct())
                .unwrap();
            let mut turns = driver.take_turns().unwrap();
            let dispatch = turns.next().unwrap();
            let finish = turns.next().unwrap();
            assert!(
                office
                    .authorize_workspace_launch(&mut start, &dispatch, &terminal, Some(&direct()))
                    .unwrap()
            );
            terminal.bind_client(TerminalClientKind::Shell);
            if replace_before_delivery {
                terminal.bind_client(TerminalClientKind::Shell);
            }
            assert_eq!(
                office
                    .authorize_workspace_launch(&mut start, &finish, &terminal, None)
                    .unwrap(),
                !replace_before_delivery
            );
            if !replace_before_delivery {
                terminal.clear_client();
            }
            assert_eq!(
                office
                    .reserve_workspace_completion(&mut start, None, None)
                    .0,
                WorkspaceStartStep::Changed
            );
            assert!(office.finish_workspace_start(&start));
        }
    }

    #[test]
    fn a_retained_restart_cannot_complete_on_a_replacement_pane() {
        let mut terminal = SessionTerminal::test_mux();
        terminal.bind_client(TerminalClientKind::Interactive);
        let mut office = authority(&terminal);
        let mut start = office.begin_workspace_start(true).unwrap();
        let observed = SessionStartObservation {
            client: true,
            ..mux()
        };
        let driver = office
            .reserve_workspace_launch(&mut start, &terminal, &observed)
            .unwrap();
        let mut turns = driver.take_turns().unwrap();
        let dispatch = turns.next().unwrap();
        assert!(
            office
                .authorize_workspace_launch(&mut start, &dispatch, &terminal, Some(&observed))
                .unwrap()
        );
        terminal.replace_mux_binding();
        assert!(
            !office
                .authorize_workspace_launch(&mut start, &turns.next().unwrap(), &terminal, None)
                .unwrap()
        );
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, None, None)
                .0,
            WorkspaceStartStep::Changed
        );
    }

    #[test]
    fn retained_pane_restart_can_settle_once_after_publishing_its_own_provider() {
        let mut terminal = SessionTerminal::test_mux();
        terminal.bind_client(TerminalClientKind::Interactive);
        let mut office = authority(&terminal);
        let mut start = office.begin_workspace_start(true).unwrap();
        let observed = SessionStartObservation {
            client: true,
            ..mux()
        };
        let driver = office
            .reserve_workspace_launch(&mut start, &terminal, &observed)
            .unwrap();
        let mut turns = driver.take_turns().unwrap();
        let restart = turns.next().unwrap();
        assert_eq!(restart.effect(), WorkspaceLaunchEffect::RetainedPane);
        assert!(
            office
                .authorize_workspace_launch(&mut start, &restart, &terminal, Some(&observed))
                .unwrap()
        );
        let permit = terminal
            .begin_session_lifecycle(&SessionSubject::fixture())
            .unwrap();
        assert!(terminal.finish_lifecycle(&permit, 1.0));
        office.fence();
        assert!(
            office
                .authorize_workspace_launch(&mut start, &turns.next().unwrap(), &terminal, None)
                .unwrap()
        );
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, None, None)
                .0,
            WorkspaceStartStep::Complete
        );
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, None, None)
                .0,
            WorkspaceStartStep::Changed
        );
    }
}
