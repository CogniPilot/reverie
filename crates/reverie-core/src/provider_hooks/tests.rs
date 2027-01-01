use super::*;
use crate::provider_launch::{Denial, LaunchPath, Publication};

fn dispatch(authority: &Authority, generation: &str) -> Dispatch {
    Dispatch::new(
        authority,
        Configuration::Prepared,
        LaunchPath::LocalMux,
        Generation::parse(generation.into()),
    )
}

fn armed_publication(authority: &Authority, ticket: &mut Dispatch) -> Publication {
    let mut launch = Publication::for_session(&authority.subject);
    assert!(
        authority
            .subject
            .retain_provider_launch(&mut launch, false)
            .unwrap()
            .is_some()
    );
    assert!(ticket.bind_publication(&mut launch));
    launch.prepare([19; 32]).unwrap();
    launch.admit_writer(true, true).unwrap().committed();
    launch.acknowledge(true).unwrap();
    launch
}

fn issue_mux(authority: &mut Authority, ticket: &mut Dispatch, launch: &mut Publication) {
    assert!(ticket.prepare(authority, Some(launch), true));
    launch.take_mux([19; 32]).unwrap();
}

#[test]
fn a_hook_cannot_bind_a_different_launch_with_identical_session_fields() {
    let original = Authority::default();
    let other = Authority::default();
    let mut publication = Publication::for_session(&original.subject);
    let mut foreign = dispatch(&other, "same");
    let mut own = dispatch(&original, "same");
    assert!(!own.bind_publication(&mut Publication::standalone_shell()));
    assert!(!foreign.bind_publication(&mut publication));
    assert!(own.bind_publication(&mut publication));
    assert!(!foreign.bind_publication(&mut publication));
}

#[test]
fn dispatch_claim_requires_its_own_acknowledgement_and_provider_revision() {
    let mut authority = Authority::default();
    let mut ticket = dispatch(&authority, "original");
    let mut launch = armed_publication(&authority, &mut ticket);
    let epoch = authority.epoch();
    let mut foreign = Authority::default();
    assert_eq!(
        ticket.begin(&mut foreign, Some(&mut launch), true),
        Err(DispatchError::Changed)
    );
    assert!(ticket.staged());
    assert_eq!(launch.claim(true), Err(Denial::ClaimProof));
    assert!(launch.acknowledged_unused());
    assert_eq!(
        ticket.begin(&mut authority, Some(&mut launch), false),
        Err(DispatchError::Publication(Denial::ClaimProof))
    );
    assert_eq!(authority.epoch(), epoch);
    assert!(launch.acknowledged_unused());
    assert!(
        ticket
            .begin(&mut authority, Some(&mut launch), true)
            .is_err()
    );
    let mut earlier = Publication::for_session(&authority.subject);
    authority.fence();
    let mut replacement = dispatch(&authority, "original");
    assert!(!replacement.bind_publication(&mut earlier));
}

#[test]
fn only_the_pending_launch_can_replace_the_issued_recovery_selection() {
    let mut authority = Authority::default();
    let mut first = dispatch(&authority, "original");
    let mut launch = armed_publication(&authority, &mut first);
    let pending = authority.subject.capture_launch_retention();
    assert_eq!(authority.subject.issued_provider_launch(), None);
    assert_eq!(
        first.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    assert!(!pending.current());
    let issued = authority.subject.issued_provider_launch();
    assert!(issued.is_some());
    assert_eq!(issued, authority.subject.pending_provider_launch());

    let mut stale = dispatch(&authority, "stale");
    let mut abandoned = armed_publication(&authority, &mut stale);
    let old = authority.subject.capture_launch_retention();
    let mut next = dispatch(&authority, "next");
    let mut replacement = armed_publication(&authority, &mut next);
    let selected = authority.subject.capture_launch_retention();
    assert!(!old.current());
    assert_eq!(
        stale.begin(&mut authority, Some(&mut abandoned), true),
        Err(DispatchError::Publication(Denial::Changed))
    );
    assert!(abandoned.acknowledged_unused());
    assert!(selected.current());
    assert_eq!(authority.subject.issued_provider_launch(), issued);
    assert_eq!(
        next.begin(&mut authority, Some(&mut replacement), true),
        Ok(true)
    );
    assert!(!selected.current());
    assert_ne!(authority.subject.issued_provider_launch(), issued);
    assert_eq!(
        authority.subject.pending_provider_launch(),
        authority.subject.issued_provider_launch()
    );
}

#[test]
fn an_execution_permit_cannot_escape_the_notification_turn() {
    let mut authority = Authority::default();
    let mut other = dispatch(&authority, "other");
    let mut foreign = armed_publication(&authority, &mut other);
    let mut ticket = dispatch(&authority, "original");
    let mut launch = armed_publication(&authority, &mut ticket);
    assert_eq!(
        ticket.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    assert!(!launch.acknowledged_unused());
    assert!(ticket.attempted(false, true));
    assert!(!ticket.dispatched());
    assert!(!ticket.can_adopt(&authority));
    assert_eq!(launch.take_mux([19; 32]), Err(Denial::MissingClaim));
    assert!(!ticket.prepare(&mut authority, Some(&mut foreign), true));
    assert!(!ticket.prepare(&mut authority, Some(&mut launch), false));
    assert!(!ticket.prepare(&mut authority, Some(&mut launch), true));
    assert!(launch.take_mux([19; 32]).is_err());
    assert!(launch.reserve_unused().is_err());
    assert!(launch.reserve_stopped().is_ok());
}

#[test]
fn provider_replacement_revokes_reserved_execution_even_after_preparation() {
    for prepared in [false, true] {
        let mut authority = Authority::default();
        let mut ticket = dispatch(&authority, "original");
        let mut launch = armed_publication(&authority, &mut ticket);
        assert_eq!(
            ticket.begin(&mut authority, Some(&mut launch), true),
            Ok(true)
        );
        if prepared {
            assert!(ticket.prepare(&mut authority, Some(&mut launch), true));
        }
        let mut next = dispatch(&authority, "successor");
        let mut second = armed_publication(&authority, &mut next);
        assert_eq!(
            next.begin(&mut authority, Some(&mut second), true),
            Ok(true)
        );
        issue_mux(&mut authority, &mut next, &mut second);
        assert!(!ticket.prepare(&mut authority, Some(&mut launch), true));
        assert_eq!(launch.take_mux([19; 32]), Err(Denial::Changed));
        let denied = ticket.settle(&mut authority, true, true, Some(&mut launch), None);
        assert!(!denied.succeeded() && !denied.fenced());
        assert!(
            next.settle(&mut authority, true, true, Some(&mut second), None)
                .succeeded()
        );
    }
}

struct ShellClient {
    terminal: crate::session_terminal::SessionTerminal,
    finish: crate::live_sessions::effects::Turn<WorkspaceLaunchEffect>,
}

impl ShellClient {
    fn reserve(subject: &SessionSubject, mux: bool) -> (Authority, WorkspaceStart, Self) {
        use crate::session_terminal::{SessionTerminal, startup::SessionStartObservation};

        let terminal = if mux {
            SessionTerminal::test_mux()
        } else {
            test_terminal()
        };
        let mut office = Authority::for_terminal(subject, &terminal);
        let mut start = office.begin_workspace_start(false).unwrap();
        let observed = SessionStartObservation {
            admitted: true,
            mux_available: mux,
            ..Default::default()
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
        let finish = turns.next().unwrap();
        (office, start, Self { terminal, finish })
    }

    fn publish(
        &mut self,
        office: &Authority,
        start: &mut WorkspaceStart,
        ticket: &Dispatch,
        launch: &Publication,
    ) {
        self.install(office, start);
        let (step, driver) = office.reserve_workspace_completion(start, Some(ticket), Some(launch));
        assert_eq!(step, WorkspaceStartStep::Publish);
        let publish = driver.unwrap().take_turns().unwrap().next().unwrap();
        assert_eq!(
            office.authorize_workspace_completion(start, ticket, Some(launch), &publish),
            WorkspaceStartStep::Publish
        );
    }

    fn install(&mut self, office: &Authority, start: &mut WorkspaceStart) {
        use crate::session_terminal::TerminalClientKind;
        if self.terminal.uses_mux() {
            self.terminal.attach_test_shell();
        }
        self.terminal.bind_client(TerminalClientKind::Shell);
        assert!(
            office
                .authorize_workspace_launch(start, &self.finish, &self.terminal, None)
                .unwrap()
        );
    }
}

#[test]
fn issuing_a_provider_does_not_authorize_early_or_aborted_publication() {
    for point in ["issued", "subscribed", "reserved", "aborted"] {
        let (mut office, mut start, mut shell) =
            ShellClient::reserve(&SessionSubject::fixture(), true);
        let mut ticket = dispatch(&office, "early");
        assert!(ticket.bind_workspace_start(&office, &start));
        let mut launch = armed_publication(&office, &mut ticket);
        assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
        issue_mux(&mut office, &mut ticket, &mut launch);
        if point != "issued" {
            shell.install(&office, &mut start);
        }
        if matches!(point, "reserved" | "aborted") {
            let (step, driver) =
                office.reserve_workspace_completion(&mut start, Some(&ticket), Some(&launch));
            assert_eq!(step, WorkspaceStartStep::Publish);
            if point == "aborted" {
                let publish = driver.unwrap().take_turns().unwrap().next().unwrap();
                assert_eq!(
                    office.authorize_workspace_completion(
                        &mut start,
                        &ticket,
                        Some(&launch),
                        &publish
                    ),
                    WorkspaceStartStep::Publish
                );
                assert_eq!(
                    office.abort_workspace_completion(&mut start, Some(&ticket), Some(&launch)),
                    WorkspaceStartFailure::ProviderUnconfirmed
                );
            }
        }
        assert!(
            !ticket
                .settle(&mut office, true, true, Some(&mut launch), None)
                .succeeded(),
            "{point}"
        );
        assert!(!launch.returned());
        assert!(office.finish_workspace_start(&start));
    }
}

#[test]
fn a_shell_cannot_report_completion_without_reserving_or_running_a_driver() {
    let mut office = Authority::default();
    let mut start = office.begin_workspace_start(false).unwrap();
    assert_eq!(
        office
            .reserve_workspace_completion(&mut start, None, None)
            .0,
        WorkspaceStartStep::Changed
    );
}

#[test]
fn provider_success_without_issuing_the_terminal_command_stays_unconfirmed() {
    let (mut authority, mut start, mut shell) =
        ShellClient::reserve(&SessionSubject::fixture(), true);
    let mut ticket = dispatch(&authority, "original");
    assert!(ticket.bind_workspace_start(&authority, &start));
    let mut launch = armed_publication(&authority, &mut ticket);
    assert_eq!(
        ticket.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    assert!(ticket.prepare(&mut authority, Some(&mut launch), true));
    assert!(!ticket.prepare(&mut authority, Some(&mut launch), true));
    assert!(!ticket.dispatched());
    assert!(!ticket.adopt(&authority));
    shell.install(&authority, &mut start);
    let (step, driver) =
        authority.reserve_workspace_completion(&mut start, Some(&ticket), Some(&launch));
    assert_eq!(step, WorkspaceStartStep::ProviderUnconfirmed);
    assert!(driver.is_none());
    let rejected = ticket.settle(&mut authority, true, true, Some(&mut launch), None);
    assert_eq!(rejected, Settlement::Rejected { fenced: true });
    assert!(!launch.returned());
    assert!(launch.take_mux([19; 32]).is_err());
    assert!(
        !ticket
            .settle(&mut authority, true, true, Some(&mut launch), None)
            .succeeded()
    );
    assert_eq!(
        authority.admit(true, Capability::Always, Some("original")),
        Admission::Refused
    );
}

#[test]
fn direct_execution_and_workspace_publication_are_both_single_use() {
    let (mut authority, mut start, mut shell) =
        ShellClient::reserve(&SessionSubject::fixture(), false);
    let mut ticket = Dispatch::new(
        &authority,
        Configuration::OptedOut,
        LaunchPath::LocalPty,
        None,
    );
    assert!(ticket.bind_workspace_start(&authority, &start));
    let mut launch = armed_publication(&authority, &mut ticket);
    let reservation = launch.reserve_direct_pty([19; 32]).unwrap();
    assert_eq!(
        ticket.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    assert_eq!(
        launch.take_reserved_direct_pty([19; 32], &reservation),
        Err(Denial::MissingClaim)
    );
    assert!(ticket.prepare(&mut authority, Some(&mut launch), true));
    launch
        .take_reserved_direct_pty([19; 32], &reservation)
        .unwrap();
    assert_eq!(
        launch.take_reserved_direct_pty([19; 32], &reservation),
        Err(Denial::DirectPtyIssued)
    );
    shell.publish(&authority, &mut start, &ticket, &launch);
    assert_eq!(
        ticket.settle(&mut authority, true, true, Some(&mut launch), None),
        Settlement::Published {
            initial: true,
            local_mux: false
        }
    );
    assert_eq!(
        ticket.settle(&mut authority, true, true, Some(&mut launch), None),
        Settlement::Confirmed
    );
}

#[test]
fn client_replacement_during_publication_keeps_an_issued_provider_unconfirmed() {
    use crate::session_terminal::TerminalClientKind;

    for replace in [false, true] {
        let (mut office, mut start, mut shell) =
            ShellClient::reserve(&SessionSubject::fixture(), false);

        let mut ticket =
            Dispatch::new(&office, Configuration::OptedOut, LaunchPath::LocalPty, None);
        assert!(ticket.bind_workspace_start(&office, &start));
        let mut launch = armed_publication(&office, &mut ticket);
        let reservation = launch.reserve_direct_pty([19; 32]).unwrap();
        assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
        assert!(ticket.prepare(&mut office, Some(&mut launch), true));
        launch
            .take_reserved_direct_pty([19; 32], &reservation)
            .unwrap();
        shell.install(&office, &mut start);

        let (step, driver) =
            office.reserve_workspace_completion(&mut start, Some(&ticket), Some(&launch));
        assert_eq!(step, WorkspaceStartStep::Publish);
        let mut turns = driver.unwrap().take_turns().unwrap();
        let publish = turns.next().unwrap();
        assert_eq!(
            office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &publish),
            WorkspaceStartStep::Publish
        );
        if replace {
            shell.terminal.bind_client(TerminalClientKind::Shell);
        }
        assert_eq!(ticket.current(&office), !replace);
        assert_eq!(
            ticket
                .settle(&mut office, true, true, Some(&mut launch), None)
                .succeeded(),
            !replace
        );
        assert_eq!(launch.returned(), !replace);
        let complete = turns.next().unwrap();
        assert_eq!(
            office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &complete),
            if replace {
                WorkspaceStartStep::ProviderUnconfirmed
            } else {
                WorkspaceStartStep::Complete
            }
        );
        assert!(office.workspace_start_retirement_current(Some(&start)));
        assert!(office.finish_workspace_start(&start));
    }
}

#[test]
fn only_a_settled_current_start_can_signal_completion() {
    let mut authority = Authority::default();
    let mut original = dispatch(&authority, "original");
    let mut launch = armed_publication(&authority, &mut original);
    assert_eq!(
        authority.admit(true, Capability::Always, Some("original")),
        Admission::Refused
    );
    assert_eq!(
        original.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    issue_mux(&mut authority, &mut original, &mut launch);
    let preparing = authority.admit(true, Capability::Always, Some("original"));
    assert_eq!(preparing, Admission::Preparing);
    assert_eq!(preparing.signal("stop", true), None);
    assert_eq!(
        original.settle(&mut authority, true, true, Some(&mut launch), None),
        Settlement::Published {
            initial: false,
            local_mux: true
        }
    );
    assert!(launch.returned());
    let current = authority.admit(true, Capability::Always, Some("original"));
    assert_eq!(current.signal("stop", true), Some(Signal::Stop));
    assert_eq!(
        current.signal("permission_prompt", true),
        Some(Signal::Blocked)
    );
    assert_eq!(current.signal("stop", false), None);
    assert_eq!(
        authority.admit(false, Capability::Always, Some("original")),
        Admission::Refused
    );
}

#[test]
fn a_stale_dispatch_cannot_revoke_a_successor_or_adopt_another_session() {
    let mut authority = Authority::default();
    let mut old = dispatch(&authority, "old");
    let mut old_launch = armed_publication(&authority, &mut old);
    let mut never_dispatched = dispatch(&authority, "never-dispatched");
    let mut unused_launch = Publication::for_session(&authority.subject);
    assert!(never_dispatched.bind_publication(&mut unused_launch));
    assert_eq!(
        old.begin(&mut authority, Some(&mut old_launch), true),
        Ok(true)
    );
    issue_mux(&mut authority, &mut old, &mut old_launch);
    let mut next = dispatch(&authority, "next");
    let mut next_launch = armed_publication(&authority, &mut next);
    assert_eq!(
        next.begin(&mut authority, Some(&mut next_launch), true),
        Ok(true)
    );
    assert!(!old.prepare(&mut authority, Some(&mut old_launch), true));
    assert!(!old.adopt(&authority));
    assert!(!next.adopt(&authority));
    issue_mux(&mut authority, &mut next, &mut next_launch);
    assert!(next.adopt(&authority));
    assert!(!next.adopt(&authority));
    assert!(
        next.settle(&mut authority, true, true, Some(&mut next_launch), None)
            .succeeded()
    );
    assert!(
        !old.settle(&mut authority, false, false, Some(&mut old_launch), None)
            .fenced()
    );
    let stale =
        never_dispatched.settle(&mut authority, true, false, Some(&mut unused_launch), None);
    assert!(!stale.succeeded() && !stale.fenced());
    assert_eq!(
        authority.admit(true, Capability::Always, Some("old")),
        Admission::Refused
    );
    assert_eq!(
        authority.admit(true, Capability::Always, Some("next")),
        Admission::Current
    );
    let mut another = Authority::default();
    assert!(!next.current(&another));
    assert!(
        !next
            .settle(&mut another, true, true, Some(&mut next_launch), None)
            .succeeded()
    );
}

#[test]
fn viewer_activation_and_report_retries_do_not_prove_a_new_start() {
    let mut authority = Authority::default();
    authority.restore_attachment();
    let mut viewer = Dispatch::new(
        &authority,
        Configuration::Prepared,
        LaunchPath::Viewer,
        Generation::parse("unused".into()),
    );
    assert!(viewer.generation().is_none());
    assert_eq!(viewer.begin(&mut authority, None, false), Ok(false));
    assert!(viewer.prepare(&mut authority, None, true));
    assert!(
        viewer
            .settle(&mut authority, true, true, None, None)
            .succeeded()
    );
    assert!(viewer.attempted(false, false));
    assert!(!viewer.attempted(false, true));
    let attachment = authority.admit(true, Capability::Always, None);
    assert_eq!(attachment, Admission::LegacyAttachment);
    assert_eq!(attachment.signal("stop", true), None);
}

#[test]
fn provider_settlement_requires_the_original_claim_and_current_configuration() {
    let mut authority = Authority::default();
    let mut original = dispatch(&authority, "original");
    let mut foreign = dispatch(&authority, "foreign");
    let mut other = armed_publication(&authority, &mut foreign);
    let mut launch = armed_publication(&authority, &mut original);
    assert!(!foreign.bind_publication(&mut launch));
    assert_eq!(
        original.begin(&mut authority, Some(&mut other), true),
        Err(DispatchError::Changed)
    );
    assert_eq!(
        original.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    issue_mux(&mut authority, &mut original, &mut launch);
    launch.settle(true);
    assert!(launch.claimed());
    assert!(
        !original
            .settle(&mut authority, true, true, None, None)
            .succeeded()
    );
    assert!(
        !original
            .settle(&mut authority, true, true, Some(&mut other), None)
            .succeeded()
    );
    assert!(launch.claimed() && other.acknowledged_unused());
    let refused = original.settle(&mut authority, true, false, Some(&mut launch), None);
    assert!(!refused.succeeded() && refused.fenced());
    assert!(launch.check_open().is_err());
    assert_eq!(
        authority.admit(true, Capability::Always, Some("original")),
        Admission::Refused
    );
}

#[test]
fn withdrawal_after_return_keeps_the_current_hook_and_publication_fenced() {
    let mut authority = Authority::default();
    let mut original = dispatch(&authority, "original");
    let mut launch = armed_publication(&authority, &mut original);
    assert_eq!(
        original.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    issue_mux(&mut authority, &mut original, &mut launch);
    assert!(
        original
            .settle(&mut authority, true, true, Some(&mut launch), None)
            .succeeded()
    );
    assert!(
        original
            .settle(&mut authority, true, true, Some(&mut launch), None)
            .succeeded()
    );
    assert!(
        original
            .settle(&mut authority, false, false, Some(&mut launch), None)
            .fenced()
    );
    assert!(launch.check_open().is_err());
    assert_eq!(
        authority.admit(true, Capability::Always, Some("original")),
        Admission::Refused
    );
}

fn worker_dispatch() -> (Authority, Dispatch, Publication) {
    let mut authority = Authority::default();
    let mut ticket = Dispatch::new(
        &authority,
        Configuration::Prepared,
        LaunchPath::WorkerPane("worker".into()),
        Generation::parse("worker".into()),
    );
    let mut launch = armed_publication(&authority, &mut ticket);
    assert_eq!(
        ticket.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    issue_mux(&mut authority, &mut ticket, &mut launch);
    (authority, ticket, launch)
}

#[test]
fn an_unissued_worker_launch_cannot_collect_early_pane_evidence() {
    let mut authority = Authority::default();
    let mut ticket = Dispatch::new(
        &authority,
        Configuration::OptedOut,
        LaunchPath::WorkerPane("worker".into()),
        None,
    );
    let mut launch = armed_publication(&authority, &mut ticket);
    assert_eq!(
        ticket.begin(&mut authority, Some(&mut launch), true),
        Ok(true)
    );
    assert!(ticket.prepare(&mut authority, Some(&mut launch), true));
    assert!(!ticket.begin_worker_pane_check(&authority, 71., Some(71.)));
    assert!(!ticket.observe_worker_pane(&authority, Some(71.), true));
    launch.take_mux([19; 32]).unwrap();
    assert!(ticket.begin_worker_pane_check(&authority, 71., Some(71.)));
    assert!(ticket.observe_worker_pane(&authority, Some(71.), true));
    let settled = ticket.settle(&mut authority, true, true, Some(&mut launch), Some(71.));
    assert_eq!(
        settled,
        Settlement::Published {
            initial: false,
            local_mux: false
        }
    );
}

#[test]
fn worker_settlement_requires_the_original_pane_at_publication() {
    for (observed, current_pid, confirmed) in [
        (false, Some(71.), false),
        (true, None, false),
        (true, Some(72.), false),
        (true, Some(71.), true),
    ] {
        let (mut authority, mut ticket, mut launch) = worker_dispatch();
        if observed {
            assert!(ticket.adopt(&authority));
            assert!(ticket.begin_worker_pane_check(&authority, 71., Some(71.)));
            assert!(!ticket.begin_worker_pane_check(&authority, 71., Some(71.)));
            assert!(ticket.observe_worker_pane(&authority, Some(71.), true));
            assert!(!ticket.observe_worker_pane(&authority, Some(71.), true));
        }
        let result = ticket.settle(&mut authority, true, true, Some(&mut launch), current_pid);
        assert_eq!(result.succeeded(), confirmed);
        assert_eq!(launch.returned(), confirmed);
    }
}

#[test]
fn a_changed_worker_pane_cannot_be_reobserved_by_the_same_dispatch() {
    for returned in [Some(72.), Some(71.)] {
        let (mut authority, mut ticket, mut launch) = worker_dispatch();
        let started = ticket.begin_worker_pane_check(&authority, 71., returned);
        assert_eq!(started, returned == Some(71.));
        if started {
            assert!(!ticket.can_adopt(&authority));
            authority.fence();
            assert!(!ticket.observe_worker_pane(&authority, Some(71.), true));
        }
        assert!(!ticket.begin_worker_pane_check(&authority, 71., Some(71.)));
        assert!(!ticket.observe_worker_pane(&authority, Some(71.), true));
        assert!(
            !ticket
                .settle(&mut authority, true, true, Some(&mut launch), Some(71.))
                .succeeded()
        );
    }
}

#[test]
fn retirement_releases_only_the_original_workspace_start() {
    let mut office = Authority::default();
    let mut other = Authority::default();
    let mut original = office.begin_workspace_start(false).unwrap();
    assert!(office.begin_workspace_start(false).is_none());
    assert!(office.workspace_start_current(&original, true));
    assert!(!other.workspace_start_current(&original, true));
    assert!(!other.finish_workspace_start(&original));
    assert!(!other.retire_workspace_start(&mut original));
    assert!(!office.workspace_start_retirement_current(None));
    office.fence();
    assert!(!office.workspace_start_current(&original, true));
    assert!(office.workspace_start_retirement_current(Some(&original)));
    assert!(office.retire_workspace_start(&mut original));
    assert!(original.retired());

    let later = office.begin_workspace_start(false).unwrap();
    assert!(!office.finish_workspace_start(&original));
    assert!(!office.retire_workspace_start(&mut original));
    assert!(office.workspace_start_current(&later, true));
    assert!(office.finish_workspace_start(&later));
    assert!(office.workspace_start_retirement_current(Some(&later)));
    assert!(office.workspace_start_retirement_current(None));
}

#[test]
fn interactive_dispatch_requires_the_original_provider_preparation() {
    use crate::provider_launch::preparation::PreparationEffect;

    let terminal = test_terminal();
    let mut office = Authority::for_terminal(&SessionSubject::fixture(), &terminal);
    let mut start = office.preparing_start(&terminal);
    let mut ticket = dispatch(&office, "prepared-interactive");
    assert!(!ticket.bind_workspace_start(&office, &start));
    let driver = office.reserve_workspace_preparation(&mut start).unwrap();
    assert!(office.reserve_workspace_preparation(&mut start,).is_none());
    for turn in driver.take_turns().unwrap() {
        assert!(office.authorize_workspace_preparation(&mut start, &turn, &terminal, true));
        if turn.effect() != PreparationEffect::Complete {
            assert!(!ticket.bind_workspace_start(&office, &start));
        }
    }
    assert!(ticket.bind_workspace_start(&office, &start));

    assert!(office.finish_workspace_start(&start));
    let mut revoked = office.preparing_start(&terminal);
    let driver = office.reserve_workspace_preparation(&mut revoked).unwrap();
    let first = driver.take_turns().unwrap().next().unwrap();
    office.fence();
    assert!(!office.authorize_workspace_preparation(&mut revoked, &first, &terminal, true));
    assert!(!dispatch(&office, "revoked-interactive").bind_workspace_start(&office, &revoked));
}

#[test]
fn a_bound_ticket_cannot_outlive_its_assignment_even_without_an_epoch_change() {
    let session = crate::live_sessions::test_session(vec![1]);
    let runtime = crate::session_terminal::runtime::Runtime::new(vec![1], false, None);
    let subject = crate::live_sessions::SessionSubject::new(
        session.clone(),
        std::rc::Rc::new(std::cell::RefCell::new(runtime)),
    );
    let mut office = Authority::new(&subject);
    let start = office.begin_workspace_start(false).unwrap();
    let mut ticket = dispatch(&office, "original");
    assert!(ticket.bind_workspace_start(&office, &start));
    session.set_owner(Some(vec![2]));
    session.set_owner(None);
    assert!(!ticket.current(&office));
    assert!(office.finish_workspace_start(&start));
}

#[test]
fn the_original_workspace_start_remains_required_through_dispatch_settlement() {
    let mut office = Authority::default();
    let mut start = office.begin_workspace_start(false).unwrap();
    let mut ticket = dispatch(&office, "starting");
    assert!(ticket.bind_workspace_start(&office, &start));
    assert!(!ticket.bind_workspace_start(&office, &start));
    let mut launch = armed_publication(&office, &mut ticket);
    assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
    assert!(!office.workspace_start_current(&start, true));
    assert!(office.workspace_start_current(&start, false));
    issue_mux(&mut office, &mut ticket, &mut launch);
    assert!(office.retire_workspace_start(&mut start));
    let later = office.begin_workspace_start(false).unwrap();
    assert!(
        !ticket
            .settle(&mut office, true, true, Some(&mut launch), None)
            .succeeded()
    );
    assert!(!launch.returned());
    assert!(office.workspace_start_current(&later, true));
}

#[test]
fn workspace_start_completion_requires_its_worker_observation_and_durable_publication() {
    let (mut office, mut start, mut shell) = ShellClient::reserve(&SessionSubject::fixture(), true);
    let mut unrelated = dispatch(&office, "unrelated");
    assert!(unrelated.bind_workspace_start(&office, &start));
    let other_publication = armed_publication(&office, &mut unrelated);
    let mut ticket = Dispatch::new(
        &office,
        Configuration::OptedOut,
        LaunchPath::WorkerPane("worker".into()),
        None,
    );
    assert!(ticket.bind_workspace_start(&office, &start));
    let mut launch = armed_publication(&office, &mut ticket);
    assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
    issue_mux(&mut office, &mut ticket, &mut launch);
    shell.install(&office, &mut start);
    let (step, driver) =
        office.reserve_workspace_completion(&mut start, Some(&ticket), Some(&other_publication));
    assert_eq!(step, WorkspaceStartStep::Changed);
    assert!(driver.is_none());
    let (step, driver) =
        office.reserve_workspace_completion(&mut start, Some(&ticket), Some(&launch));
    assert_eq!(step, WorkspaceStartStep::ObservePane);
    let driver = driver.unwrap();
    let mut turns = driver.take_turns().unwrap();
    assert!(driver.take_turns().is_none());
    let observe = turns.next().unwrap();
    let publish = turns.next().unwrap();
    let complete = turns.next().unwrap();
    assert!(turns.next().is_none());
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &publish),
        WorkspaceStartStep::Changed
    );
    assert!(!publish.admitted());
    assert_eq!(
        office.authorize_workspace_completion(
            &mut start,
            &unrelated,
            Some(&other_publication),
            &observe,
        ),
        WorkspaceStartStep::Changed
    );
    assert!(!observe.admitted());
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &observe),
        WorkspaceStartStep::ObservePane
    );
    assert!(observe.admitted());
    assert!(ticket.begin_worker_pane_check(&office, 71., Some(71.)));
    assert!(ticket.observe_worker_pane(&office, Some(71.), true));
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &publish),
        WorkspaceStartStep::Publish
    );
    assert!(publish.admitted());
    assert!(
        ticket
            .settle(&mut office, true, true, Some(&mut launch), Some(71.))
            .succeeded()
    );
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &complete),
        WorkspaceStartStep::Complete
    );
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &complete),
        WorkspaceStartStep::Changed
    );
}

#[test]
fn workspace_start_abandonment_keeps_a_claimed_provider_held_until_original_retirement() {
    let (mut office, mut start, mut shell) = ShellClient::reserve(&SessionSubject::fixture(), true);
    let mut ticket = dispatch(&office, "original");
    assert!(ticket.bind_workspace_start(&office, &start));
    let mut launch = armed_publication(&office, &mut ticket);
    assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
    issue_mux(&mut office, &mut ticket, &mut launch);
    shell.install(&office, &mut start);
    let (step, driver) =
        office.reserve_workspace_completion(&mut start, Some(&ticket), Some(&launch));
    assert_eq!(step, WorkspaceStartStep::Publish);
    let driver = driver.unwrap();
    let mut turns = driver.take_turns().unwrap();
    let publish = turns.next().unwrap();
    let complete = turns.next().unwrap();
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &publish),
        WorkspaceStartStep::Publish
    );
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &complete),
        WorkspaceStartStep::ProviderUnconfirmed
    );
    assert_eq!(
        office.abort_workspace_completion(&mut start, Some(&ticket), Some(&launch)),
        WorkspaceStartFailure::ProviderUnconfirmed
    );
    assert!(office.retire_workspace_start(&mut start));
    let replacement = office.begin_workspace_start(false).unwrap();
    assert_eq!(
        office.abort_workspace_completion(&mut start, Some(&ticket), Some(&launch)),
        WorkspaceStartFailure::Stopped
    );
    assert!(office.workspace_start_current(&replacement, true));
}

#[test]
fn a_missing_pane_observation_closes_the_completion_driver() {
    let (mut office, mut start, mut shell) = ShellClient::reserve(&SessionSubject::fixture(), true);
    let mut ticket = Dispatch::new(
        &office,
        Configuration::OptedOut,
        LaunchPath::WorkerPane("worker".into()),
        None,
    );
    assert!(ticket.bind_workspace_start(&office, &start));
    let mut launch = armed_publication(&office, &mut ticket);
    assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
    issue_mux(&mut office, &mut ticket, &mut launch);
    shell.install(&office, &mut start);
    let (_, driver) = office.reserve_workspace_completion(&mut start, Some(&ticket), Some(&launch));
    let driver = driver.unwrap();
    let mut turns = driver.take_turns().unwrap();
    let observe = turns.next().unwrap();
    let publish = turns.next().unwrap();
    let complete = turns.next().unwrap();
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &observe),
        WorkspaceStartStep::ObservePane
    );
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &publish),
        WorkspaceStartStep::Changed
    );
    assert!(!publish.admitted());
    assert!(ticket.begin_worker_pane_check(&office, 71., Some(71.)));
    assert!(ticket.observe_worker_pane(&office, Some(71.), true));
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &publish),
        WorkspaceStartStep::Changed
    );
    assert!(office.retire_workspace_start(&mut start));
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &ticket, Some(&launch), &complete),
        WorkspaceStartStep::Stopped
    );
    assert!(!complete.admitted());
}

#[test]
fn confirmed_workspace_provider_settlement_completes_the_initial_admission() {
    for (current_transport, owner_changed, succeeds) in [
        (true, false, true),
        (true, true, false),
        (false, false, false),
    ] {
        let session = crate::live_sessions::test_session(vec![1]);
        let subject = crate::live_sessions::SessionSubject::new(
            session.clone(),
            std::rc::Rc::new(std::cell::RefCell::new(
                crate::session_terminal::runtime::Runtime::new(vec![1], false, None),
            )),
        );
        let (mut office, mut start, mut shell) = ShellClient::reserve(&subject, true);
        let mut original = office.capture_publication(PublicationScope::Runtime);
        assert!(office.bind_initial_launch(&mut original));
        let mut ticket = dispatch(&office, "workspace");
        assert!(ticket.bind_workspace_start(&office, &start));
        let mut launch = armed_publication(&office, &mut ticket);
        assert_eq!(ticket.begin(&mut office, Some(&mut launch), true), Ok(true));
        issue_mux(&mut office, &mut ticket, &mut launch);
        shell.publish(&office, &mut start, &ticket, &launch);
        if owner_changed {
            session.set_owner(Some(vec![2]));
            session.set_owner(None);
        }
        let result = ticket.settle(
            &mut office,
            true,
            current_transport,
            Some(&mut launch),
            None,
        );
        assert_eq!(result.succeeded(), succeeds);
        assert_eq!(launch.returned(), succeeds);
        assert_eq!(
            office.admit(true, Capability::Always, Some("workspace")),
            if succeeds {
                Admission::Current
            } else {
                Admission::Refused
            },
        );
        assert_eq!(office.check_initial_launch(false), succeeds);
        assert!(office.initial_launch_bound());
    }
}

#[test]
fn attaching_a_workspace_viewer_keeps_the_initial_admission_pending() {
    let (mut office, mut start, mut shell) = ShellClient::reserve(&SessionSubject::fixture(), true);
    let mut original = office.capture_publication(PublicationScope::Runtime);
    assert!(office.bind_initial_launch(&mut original));
    let mut viewer = Dispatch::new(&office, Configuration::OptedOut, LaunchPath::Viewer, None);
    assert!(viewer.bind_workspace_start(&office, &start));
    assert_eq!(viewer.begin(&mut office, None, false), Ok(false));
    assert!(viewer.prepare(&mut office, None, true));
    shell.install(&office, &mut start);
    let (step, driver) = office.reserve_workspace_completion(&mut start, Some(&viewer), None);
    assert_eq!(step, WorkspaceStartStep::Publish);
    let driver = driver.unwrap();
    let mut turns = driver.take_turns().unwrap();
    let publish = turns.next().unwrap();
    let complete = turns.next().unwrap();
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &viewer, None, &publish),
        WorkspaceStartStep::Publish
    );
    assert!(
        viewer
            .settle(&mut office, true, true, None, None)
            .succeeded()
    );
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &viewer, None, &complete),
        WorkspaceStartStep::Complete
    );
    assert!(office.check_initial_launch(true));
    assert!(!office.check_initial_launch(false));
}
