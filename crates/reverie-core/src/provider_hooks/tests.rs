use super::*;
use crate::provider_launch::Publication;

fn dispatch(authority: &Authority, generation: &str) -> Dispatch {
    Dispatch::new(
        authority,
        Configuration::Prepared,
        false,
        Generation::parse(generation.into()),
        false,
    )
}

fn claimed_publication(ticket: &mut Dispatch) -> Publication {
    let mut launch = Publication::default();
    assert!(ticket.bind_publication(&mut launch));
    launch.prepare([19; 32]).unwrap();
    launch.admit_writer(true, true).unwrap();
    launch.acknowledge(true).unwrap();
    launch.claim(true).unwrap();
    launch
}

#[test]
fn only_a_settled_current_start_can_signal_completion() {
    let mut authority = Authority::default();
    let mut original = dispatch(&authority, "original");
    let mut launch = claimed_publication(&mut original);
    assert_eq!(
        authority.admit(true, Capability::Always, Some("original")),
        Admission::Refused
    );
    assert!(matches!(
        original.begin(&mut authority, Some(&launch)),
        Begin::Dispatched { fenced: true }
    ));
    assert!(original.prepare(&mut authority));
    let preparing = authority.admit(true, Capability::Always, Some("original"));
    assert_eq!(preparing, Admission::Preparing);
    assert_eq!(preparing.signal("stop", true), None);
    assert!(
        original
            .settle(&mut authority, true, true, Some(&mut launch), None, None)
            .succeeded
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
    let mut old_launch = claimed_publication(&mut old);
    let mut never_dispatched = dispatch(&authority, "never-dispatched");
    let mut unused_launch = Publication::default();
    assert!(never_dispatched.bind_publication(&mut unused_launch));
    assert!(matches!(
        old.begin(&mut authority, Some(&old_launch)),
        Begin::Dispatched { .. }
    ));
    assert!(old.prepare(&mut authority));
    let mut next = dispatch(&authority, "next");
    let mut next_launch = claimed_publication(&mut next);
    assert!(matches!(
        next.begin(&mut authority, Some(&next_launch)),
        Begin::Dispatched { .. }
    ));
    assert!(!old.prepare(&mut authority));
    assert!(!old.adopt(&authority));
    assert!(next.adopt(&authority));
    assert!(!next.adopt(&authority));
    assert!(next.prepare(&mut authority));
    assert!(
        next.settle(
            &mut authority,
            true,
            true,
            Some(&mut next_launch),
            None,
            None
        )
        .succeeded
    );
    assert!(
        !old.settle(
            &mut authority,
            false,
            false,
            Some(&mut old_launch),
            None,
            None
        )
        .fenced
    );
    let stale = never_dispatched.settle(
        &mut authority,
        true,
        false,
        Some(&mut unused_launch),
        None,
        None,
    );
    assert!(!stale.succeeded && !stale.fenced);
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
            .settle(&mut another, true, true, Some(&mut next_launch), None, None)
            .succeeded
    );
}

#[test]
fn viewer_activation_and_report_retries_do_not_prove_a_new_start() {
    let mut authority = Authority::default();
    authority.restore_attachment();
    let mut viewer = Dispatch::new(
        &authority,
        Configuration::Prepared,
        true,
        Generation::parse("unused".into()),
        false,
    );
    assert!(viewer.generation().is_none());
    assert!(matches!(
        viewer.begin(&mut authority, None),
        Begin::Dispatched { fenced: false }
    ));
    assert!(viewer.prepare(&mut authority));
    assert!(
        viewer
            .settle(&mut authority, true, true, None, None, None)
            .succeeded
    );
    assert!(viewer.attempted(false, false));
    assert!(!viewer.attempted(false, true));
    let attachment = authority.admit(true, Capability::Always, None);
    assert_eq!(attachment, Admission::LegacyAttachment);
    assert_eq!(attachment.signal("stop", true), None);

    let mut reports = SupervisedReports::default();
    assert!(reports.admit("first".into(), 7.0, 10.0));
    assert!(!reports.admit("first".into(), 7.0, 20.0));
    assert!(reports.admit("other".into(), 1.0, 20.0));
    assert!(reports.admit("first".into(), 1.0, 60_010.0));
}

#[test]
fn provider_settlement_requires_the_original_claim_and_current_configuration() {
    let mut authority = Authority::default();
    let mut original = dispatch(&authority, "original");
    let mut foreign = dispatch(&authority, "foreign");
    let mut other = claimed_publication(&mut foreign);
    let mut launch = claimed_publication(&mut original);
    assert!(!foreign.bind_publication(&mut launch));
    assert!(matches!(
        original.begin(&mut authority, Some(&other)),
        Begin::Changed
    ));
    assert!(matches!(
        original.begin(&mut authority, Some(&launch)),
        Begin::Dispatched { .. }
    ));
    assert!(original.prepare(&mut authority));
    launch.settle(true);
    assert!(launch.claimed());
    assert!(
        !original
            .settle(&mut authority, true, true, None, None, None)
            .succeeded
    );
    assert!(
        !original
            .settle(&mut authority, true, true, Some(&mut other), None, None)
            .succeeded
    );
    assert!(launch.claimed() && other.claimed());
    let refused = original.settle(&mut authority, true, false, Some(&mut launch), None, None);
    assert!(!refused.succeeded && refused.fenced);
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
    let mut launch = claimed_publication(&mut original);
    assert!(matches!(
        original.begin(&mut authority, Some(&launch)),
        Begin::Dispatched { .. }
    ));
    assert!(original.prepare(&mut authority));
    assert!(
        original
            .settle(&mut authority, true, true, Some(&mut launch), None, None)
            .succeeded
    );
    assert!(
        original
            .settle(&mut authority, true, true, Some(&mut launch), None, None)
            .succeeded
    );
    assert!(
        original
            .settle(&mut authority, false, false, Some(&mut launch), None, None)
            .fenced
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
        false,
        Generation::parse("worker".into()),
        true,
    );
    let launch = claimed_publication(&mut ticket);
    assert!(matches!(
        ticket.begin(&mut authority, Some(&launch)),
        Begin::Dispatched { .. }
    ));
    assert!(ticket.prepare(&mut authority));
    (authority, ticket, launch)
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
        let result = ticket.settle(
            &mut authority,
            true,
            true,
            Some(&mut launch),
            current_pid,
            None,
        );
        assert_eq!(result.succeeded, confirmed);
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
                .settle(
                    &mut authority,
                    true,
                    true,
                    Some(&mut launch),
                    Some(71.),
                    None
                )
                .succeeded
        );
    }
}

#[test]
fn retirement_releases_only_the_original_workspace_start() {
    let mut office = Authority::default();
    let mut other = Authority::default();
    let mut original = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    assert!(
        office
            .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
            .is_none()
    );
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

    let later = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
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

    let mut office = Authority::default();
    let mut start = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), true)
        .unwrap();
    let mut ticket = dispatch(&office, "prepared-interactive");
    assert!(!ticket.bind_workspace_start(&office, &start));
    let driver = office.reserve_workspace_preparation(&mut start).unwrap();
    assert!(office.reserve_workspace_preparation(&mut start,).is_none());
    for turn in driver.take_turns().unwrap() {
        assert!(office.authorize_workspace_preparation(&mut start, &turn, true));
        if turn.effect() != PreparationEffect::Complete {
            assert!(!ticket.bind_workspace_start(&office, &start));
        }
    }
    assert!(ticket.bind_workspace_start(&office, &start));

    assert!(office.finish_workspace_start(&start));
    let mut revoked = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), true)
        .unwrap();
    let driver = office.reserve_workspace_preparation(&mut revoked).unwrap();
    let first = driver.take_turns().unwrap().next().unwrap();
    office.fence();
    assert!(!office.authorize_workspace_preparation(&mut revoked, &first, true));
    assert!(!dispatch(&office, "revoked-interactive").bind_workspace_start(&office, &revoked));
}

#[test]
fn a_bound_ticket_cannot_outlive_its_assignment_even_without_an_epoch_change() {
    let mut office = Authority::default();
    let session = crate::live_sessions::test_session(vec![1]);
    let runtime = crate::session_terminal::runtime::Runtime::new(vec![1], false, None);
    let subject = crate::live_sessions::SessionSubject::new(
        session.clone(),
        std::rc::Rc::new(std::cell::RefCell::new(runtime)),
    );
    let start = office.begin_workspace_start(&subject, false).unwrap();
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
    let mut start = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    let mut ticket = dispatch(&office, "starting");
    assert!(ticket.bind_workspace_start(&office, &start));
    assert!(!ticket.bind_workspace_start(&office, &start));
    let mut launch = claimed_publication(&mut ticket);
    assert!(matches!(
        ticket.begin(&mut office, Some(&launch)),
        Begin::Dispatched { fenced: true }
    ));
    assert!(!office.workspace_start_current(&start, true));
    assert!(office.workspace_start_current(&start, false));
    assert!(ticket.prepare(&mut office));
    assert!(office.retire_workspace_start(&mut start));
    let later = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    assert!(
        !ticket
            .settle(&mut office, true, true, Some(&mut launch), None, None)
            .succeeded
    );
    assert!(!launch.returned());
    assert!(office.workspace_start_current(&later, true));
}

#[test]
fn workspace_start_completion_requires_its_worker_observation_and_durable_publication() {
    let mut office = Authority::default();
    let mut start = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    let mut unrelated = dispatch(&office, "unrelated");
    assert!(unrelated.bind_workspace_start(&office, &start));
    let other_publication = claimed_publication(&mut unrelated);
    let mut ticket = Dispatch::new(&office, Configuration::OptedOut, false, None, true);
    assert!(ticket.bind_workspace_start(&office, &start));
    let mut launch = claimed_publication(&mut ticket);
    assert!(matches!(
        ticket.begin(&mut office, Some(&launch)),
        Begin::Dispatched { .. }
    ));
    assert!(ticket.prepare(&mut office));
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
            .settle(&mut office, true, true, Some(&mut launch), Some(71.), None)
            .succeeded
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
    let mut office = Authority::default();
    let mut start = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    let mut ticket = dispatch(&office, "original");
    assert!(ticket.bind_workspace_start(&office, &start));
    let launch = claimed_publication(&mut ticket);
    assert!(matches!(
        ticket.begin(&mut office, Some(&launch)),
        Begin::Dispatched { .. }
    ));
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
    let replacement = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    assert_eq!(
        office.abort_workspace_completion(&mut start, Some(&ticket), Some(&launch)),
        WorkspaceStartFailure::Stopped
    );
    assert!(office.workspace_start_current(&replacement, true));
}

#[test]
fn a_missing_pane_observation_closes_the_completion_driver() {
    let mut office = Authority::default();
    let mut start = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    let mut ticket = Dispatch::new(&office, Configuration::OptedOut, false, None, true);
    assert!(ticket.bind_workspace_start(&office, &start));
    let launch = claimed_publication(&mut ticket);
    assert!(matches!(
        ticket.begin(&mut office, Some(&launch)),
        Begin::Dispatched { .. }
    ));
    assert!(ticket.prepare(&mut office));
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
    for (current_transport, final_owner, succeeds) in [
        (true, Some(&[2][..]), true),
        (true, Some(&[3][..]), false),
        (false, Some(&[2][..]), false),
        (true, None, false),
    ] {
        let mut office = Authority::default();
        assert!(office.bind_initial_launch(vec![1], Some(vec![2])));
        let start = office
            .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
            .unwrap();
        let mut ticket = dispatch(&office, "workspace");
        assert!(ticket.bind_workspace_start(&office, &start));
        let mut launch = claimed_publication(&mut ticket);
        assert!(matches!(
            ticket.begin(&mut office, Some(&launch)),
            Begin::Dispatched { .. }
        ));
        assert!(ticket.prepare(&mut office));
        let result = ticket.settle(
            &mut office,
            true,
            current_transport,
            Some(&mut launch),
            None,
            final_owner.map(|owner| InitialLaunchSubject {
                mode: &[1],
                owner: Some(owner),
            }),
        );
        assert_eq!(result.succeeded, succeeds);
        assert_eq!(launch.returned(), succeeds);
        assert_eq!(
            office.admit(true, Capability::Always, Some("workspace")),
            if succeeds {
                Admission::Current
            } else {
                Admission::Refused
            },
        );
        assert_eq!(
            office.check_initial_launch(&[4], Some(&[4]), false),
            succeeds
        );
        assert!(office.initial_launch_bound());
    }
}

#[test]
fn attaching_a_workspace_viewer_keeps_the_initial_admission_pending() {
    let mut office = Authority::default();
    assert!(office.bind_initial_launch(vec![1], Some(vec![2])));
    let mut start = office
        .begin_workspace_start(&crate::live_sessions::SessionSubject::fixture(), false)
        .unwrap();
    let mut viewer = Dispatch::new(&office, Configuration::OptedOut, true, None, false);
    assert!(viewer.bind_workspace_start(&office, &start));
    assert!(matches!(
        viewer.begin(&mut office, None),
        Begin::Dispatched { fenced: false }
    ));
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
            .settle(&mut office, true, true, None, None, None)
            .succeeded
    );
    assert_eq!(
        office.authorize_workspace_completion(&mut start, &viewer, None, &complete),
        WorkspaceStartStep::Complete
    );
    assert!(office.check_initial_launch(&[1], Some(&[2]), true));
    assert!(!office.check_initial_launch(&[4], Some(&[4]), false));
}
