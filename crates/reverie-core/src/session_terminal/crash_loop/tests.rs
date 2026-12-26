use crate::session_terminal::{
    PanePlacement, SessionTerminal, TerminalClientKind, live_status::Status,
};

#[test]
fn client_exit_updates_only_the_current_registration_and_its_bound_role() {
    let mut terminal = SessionTerminal::new(PanePlacement::Docker, false, true, false);
    let viewer = terminal.bind_client(TerminalClientKind::Interactive);
    assert!(terminal.begin_client_exit(&viewer));
    let prompt = terminal.bind_client(TerminalClientKind::Prompt);
    terminal.live_status_mut().set_client_pid(Some(41.));
    terminal.live_status_mut().set_status(Status::Busy);

    assert!(
        terminal
            .finish_client_exit(&viewer, true, true, 1, 1.)
            .is_none()
    );
    assert_eq!(terminal.live_status().client_pid(), Some(41.));
    assert!(!terminal.client_lost());
    assert!(terminal.begin_client_exit(&prompt));
    let exited = terminal
        .finish_client_exit(&prompt, true, true, 0, 2.)
        .unwrap();
    assert_eq!(exited.kind, TerminalClientKind::Prompt);
    assert_eq!(terminal.live_status().client_pid(), None);
    assert_eq!(terminal.live_status().status(), Status::Busy);
    assert!(!terminal.client_lost());

    let shell = terminal.bind_client(TerminalClientKind::Shell);
    assert!(terminal.begin_client_exit(&shell));
    let exited = terminal
        .finish_client_exit(&shell, true, true, 1, 3.)
        .unwrap();
    assert_eq!(exited.kind, TerminalClientKind::Shell);
    assert_eq!(terminal.live_status().status(), Status::Idle);
    assert!(
        terminal
            .finish_client_exit(&shell, true, true, 1, 4.)
            .is_none()
    );
}

#[test]
fn the_cutoff_is_exclusive_and_a_clean_exit_clears_the_window() {
    let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
    for now in [0., 1., 2., 3., 10_000.] {
        assert_eq!(terminal.record_interactive_exit(false, true, 1, now), None);
    }
    assert!(!terminal.respawn_blocked());
    assert_eq!(
        terminal.record_interactive_exit(false, true, 0, 10_001.),
        None
    );
    for now in [10_002., 10_003., 10_004., 10_005.] {
        assert_eq!(terminal.record_interactive_exit(false, true, 1, now), None);
    }
    assert_eq!(
        terminal.record_interactive_exit(false, true, 1, 10_006.),
        Some(5)
    );
    assert!(terminal.respawn_blocked());
}

#[test]
fn a_trip_is_reported_once_and_owner_recovery_keeps_the_original_brake() {
    let mut terminal = SessionTerminal::new(PanePlacement::Docker, false, true, false);
    for now in [0., 1., 2., 3.] {
        assert_eq!(terminal.record_interactive_exit(true, true, 1, now), None);
    }
    assert_eq!(terminal.record_interactive_exit(true, true, 1, 4.), Some(5));
    assert!(terminal.client_lost());
    assert_eq!(terminal.record_interactive_exit(true, true, 0, 5.), None);
    assert!(terminal.respawn_blocked());

    terminal.reopen_recovered_pane();
    assert!(!terminal.respawn_blocked());
    assert_eq!(terminal.record_interactive_exit(true, true, 1, 6.), Some(1));
    terminal.reset_respawn_breaker();
    assert_eq!(terminal.record_interactive_exit(true, true, 1, 7.), None);
    assert!(!terminal.respawn_blocked());
}

#[test]
fn shutdown_exit_cannot_trip_an_inactive_session() {
    let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
    for now in [0., 1., 2., 3.] {
        assert_eq!(terminal.record_interactive_exit(false, false, 1, now), None);
    }
    terminal.mark_stopped();
    assert_eq!(terminal.record_interactive_exit(false, false, 1, 4.), None);
    assert!(!terminal.respawn_blocked());
}
