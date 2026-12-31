use super::*;
use crate::session_terminal::runtime::Runtime;
use crate::{
    live_sessions::SessionOrigin,
    session_terminal::{PanePlacement, TerminalClientKind},
};
use std::cell::RefCell;

struct Fixture {
    session: Rc<SessionIdentity>,
    runtime: Rc<RefCell<Runtime>>,
    subject: SessionSubject,
    hooks: Authority,
    pane: SessionTerminal,
}

fn terminal() -> SessionTerminal {
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

impl Fixture {
    fn new() -> Self {
        let session = SessionIdentity::new(vec![1], SessionOrigin::default(), None, Rc::default());
        session.add_child(vec![4]);
        let runtime = Rc::new(RefCell::new(Runtime::new(vec![2], false, None)));
        let pane = terminal();
        let (subject, hooks) =
            SessionSubject::with_provider(Rc::clone(&session), Rc::clone(&runtime), &pane);
        Self {
            hooks,
            subject,
            session,
            runtime,
            pane,
        }
    }

    fn capture(&self, target: StopTarget) -> SessionStop {
        StopSelection::capture(&self.subject, &self.pane).into_stop(target)
    }

    fn active(&mut self, target: StopTarget) -> SessionStop {
        let mut stop = self.capture(target);
        stop.begin(&mut self.pane, &mut self.hooks, StopClient::Console)
            .unwrap();
        stop
    }
}

#[test]
fn restored_runtime_and_owner_names_do_not_revive_an_earlier_capture() {
    let mut f = Fixture::new();
    let mut stop = f.capture(StopTarget::Mux);
    f.session.set_owner(Some(vec![7]));
    f.session.set_owner(None);
    assert_eq!(
        stop.begin(&mut f.pane, &mut f.hooks, StopClient::Console),
        Err(StopError::SessionChanged)
    );
    let mut stop = f.capture(StopTarget::Mux);
    let saved = f.runtime.borrow().snapshot();
    f.runtime.borrow_mut().select(vec![3], false);
    assert!(f.runtime.borrow_mut().restore(&saved));
    assert_eq!(
        stop.begin(&mut f.pane, &mut f.hooks, StopClient::Console),
        Err(StopError::SessionChanged)
    );
    assert!(!f.pane.stopped());
}

#[test]
fn only_the_active_capture_can_drive_or_release_the_original_terminal() {
    let mut f = Fixture::new();
    let mut original = f.capture(StopTarget::Direct);
    let mut stop = f.active(StopTarget::Detach);
    let mut foreign = terminal();
    assert_eq!(
        stop.take_client(&mut foreign),
        Err(StopError::SessionChanged)
    );
    assert!(!stop.finish(&mut foreign));
    assert_eq!(
        original.begin(&mut f.pane, &mut f.hooks, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    let mut concurrent = f.capture(StopTarget::Direct);
    assert_eq!(
        concurrent.begin(&mut f.pane, &mut f.hooks, StopClient::Absent),
        Err(StopError::InProgress)
    );
    assert!(!concurrent.finish(&mut f.pane));
    assert_eq!(
        stop.take_client(&mut f.pane),
        Ok(StopClientEffect::DetachConsole)
    );
    assert_eq!(stop.settle_client(&mut f.pane), Ok(StopMuxEffect::Detach));
    assert_eq!(
        stop.settle_mux(
            &mut f.pane,
            StopMuxObservation::NotIssued { registered: true }
        ),
        Ok(())
    );
    assert!(stop.finish(&mut f.pane));
    assert!(!stop.current(&f.pane));
    assert!(!concurrent.current(&f.pane));
    assert_eq!(
        concurrent.begin(&mut f.pane, &mut f.hooks, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    assert_eq!(
        stop.begin(&mut f.pane, &mut f.hooks, StopClient::Console),
        Err(StopError::SessionChanged)
    );
}

#[test]
fn a_replacement_that_has_already_exited_revokes_both_pending_and_active_stops() {
    let mut f = Fixture::new();
    let mut pending = f.capture(StopTarget::Direct);
    f.pane.bind_client(TerminalClientKind::Shell);
    f.pane.clear_client();
    assert_eq!(
        pending.begin(&mut f.pane, &mut f.hooks, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    let mut stop = f.active(StopTarget::Mux);
    f.pane.bind_client(TerminalClientKind::Shell);
    f.pane.clear_client();
    assert_eq!(
        stop.take_client(&mut f.pane),
        Err(StopError::SessionChanged)
    );
    assert!(stop.finish(&mut f.pane));
    assert!(f.active(StopTarget::Mux).finish(&mut f.pane));
}

#[test]
fn only_an_undispatched_empty_slot_or_a_confirmed_removal_can_settle_a_mux_stop() {
    use StopMuxObservation::{Acknowledged, NotIssued, Refused};
    for (observation, confirmed) in [
        (NotIssued { registered: false }, true),
        (NotIssued { registered: true }, false),
        (Acknowledged { registered: false }, true),
        (Acknowledged { registered: true }, false),
        (Refused, false),
    ] {
        let mut f = Fixture::new();
        let mut stop = f.active(StopTarget::Mux);
        stop.take_client(&mut f.pane).unwrap();
        assert_eq!(stop.settle_client(&mut f.pane), Ok(StopMuxEffect::End));
        let expected = if confirmed {
            Ok(())
        } else {
            Err(StopError::Unconfirmed)
        };
        assert_eq!(stop.settle_mux(&mut f.pane, observation), expected);
        assert_eq!(f.session.child_agents().is_empty(), confirmed);
        assert_eq!(
            stop.settle_mux(&mut f.pane, Acknowledged { registered: false }),
            Err(StopError::OutOfOrder)
        );
        assert!(stop.finish(&mut f.pane));
    }
}

#[test]
fn original_exit_can_settle_but_an_unconfirmed_stop_keeps_the_child_links() {
    let mut f = Fixture::new();
    let client = f.pane.bind_client(TerminalClientKind::Shell);
    let mut stop = f.active(StopTarget::CandidatePane(StopClient::Console));
    assert_eq!(
        stop.take_client(&mut f.pane),
        Ok(StopClientEffect::RequireConsoleExit)
    );
    assert!(f.pane.begin_client_exit(&client));
    assert!(
        f.pane
            .finish_client_exit(&client, false, true, 0, 0.0)
            .is_some()
    );
    assert_eq!(
        stop.settle_client(&mut f.pane),
        Ok(StopMuxEffect::EndCandidate)
    );
    assert_eq!(
        stop.settle_mux(&mut f.pane, StopMuxObservation::Refused),
        Err(StopError::Unconfirmed)
    );
    assert_eq!(
        stop.settle_mux(
            &mut f.pane,
            StopMuxObservation::Acknowledged { registered: false }
        ),
        Err(StopError::OutOfOrder)
    );
    assert_eq!(f.session.child_agents(), vec![vec![4]]);
    assert!(stop.finish(&mut f.pane));
    let mut retry = f.active(StopTarget::CandidateEmpty(StopClient::Console));
    retry.take_client(&mut f.pane).unwrap();
    assert_eq!(
        retry.settle_client(&mut f.pane),
        Ok(StopMuxEffect::VerifyEmpty)
    );
    assert_eq!(
        retry.settle_mux(
            &mut f.pane,
            StopMuxObservation::NotIssued { registered: false }
        ),
        Ok(())
    );
    assert!(f.session.child_agents().is_empty());
    assert!(retry.finish(&mut f.pane));
}

#[test]
fn revocation_before_settlement_does_not_publish_an_obsolete_result() {
    let mut f = Fixture::new();
    let mut stop = f.active(StopTarget::Mux);
    stop.take_client(&mut f.pane).unwrap();
    stop.settle_client(&mut f.pane).unwrap();
    f.session.set_owner(Some(vec![9]));
    assert_eq!(
        stop.settle_mux(
            &mut f.pane,
            StopMuxObservation::Acknowledged { registered: false }
        ),
        Err(StopError::SessionChanged)
    );
    assert_eq!(f.session.child_agents(), vec![vec![4]]);
    assert!(stop.finish(&mut f.pane));
}

#[test]
fn only_the_original_provider_can_be_fenced_and_only_its_own_stop_can_follow_it() {
    let mut f = Fixture::new();
    let mut pending = f.capture(StopTarget::Direct);
    let mut foreign = Fixture::new();
    assert_eq!(
        pending.begin(&mut f.pane, &mut foreign.hooks, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    assert!(f.pane.stop_available());
    assert_eq!(foreign.hooks.epoch(), 0);
    assert_eq!(f.hooks.epoch(), 0);
    f.hooks.attach_verified_worker(None);
    assert!(!pending.current(&f.pane));
    let mut stop = f.active(StopTarget::Mux);
    assert!(stop.current(&f.pane));
    assert_eq!(f.hooks.epoch(), 2);
    stop.take_client(&mut f.pane).unwrap();
    stop.settle_client(&mut f.pane).unwrap();
    f.hooks.attach_verified_worker(None);
    assert_eq!(
        stop.settle_mux(
            &mut f.pane,
            StopMuxObservation::Acknowledged { registered: false }
        ),
        Err(StopError::SessionChanged)
    );
    assert_eq!(f.session.child_agents(), vec![vec![4]]);
    assert!(stop.finish(&mut f.pane));
    assert!(f.active(StopTarget::Mux).finish(&mut f.pane));
}

#[test]
fn candidate_observations_are_bound_before_lookup_and_cannot_substitute_a_client() {
    let mut f = Fixture::new();
    let select = || StopSelection::capture(&f.subject, &f.pane);
    let pending = select();
    f.hooks.fence();
    assert!(matches!(
        pending.candidate(&f.pane, true, CandidateMux::Empty, CandidateClient::Absent),
        Err(CandidateError::Changed)
    ));
    let mut stop = select()
        .candidate(
            &f.pane,
            true,
            CandidateMux::Direct,
            CandidateClient::VerifiedConsole,
        )
        .unwrap();
    assert_eq!(
        stop.begin(&mut f.pane, &mut f.hooks, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    assert!(f.pane.stop_available());
    assert_eq!(f.hooks.epoch(), 1);
    stop.begin(&mut f.pane, &mut f.hooks, StopClient::Console)
        .unwrap();
    assert_eq!(
        stop.take_client(&mut f.pane),
        Ok(StopClientEffect::RequireConsoleExit)
    );
    assert!(stop.finish(&mut f.pane));
}

#[test]
fn a_pid_never_supplies_missing_transport_authority() {
    let mut f = Fixture::new();
    f.pane.live_status_mut().set_client_pid(Some(17.0));
    f.session.set_owner(Some(vec![0xd800]));
    let candidate = |mux| {
        StopSelection::capture(&f.subject, &f.pane).candidate(
            &f.pane,
            true,
            mux,
            CandidateClient::Absent,
        )
    };
    for mux in [
        CandidateMux::Direct,
        CandidateMux::Empty,
        CandidateMux::Unverified,
        CandidateMux::Guarded {
            session: &[2],
            owner: Some(&[0xd800]),
        },
        CandidateMux::Guarded {
            session: &[1],
            owner: Some(&[0xfffd]),
        },
    ] {
        assert!(matches!(candidate(mux), Err(CandidateError::Unavailable)));
    }
    let mut original = candidate(CandidateMux::Guarded {
        session: &[1],
        owner: Some(&[0xd800]),
    })
    .unwrap();
    original
        .begin(&mut f.pane, &mut f.hooks, StopClient::Absent)
        .unwrap();
    assert_eq!(
        original.take_client(&mut f.pane),
        Ok(StopClientEffect::None)
    );
    assert_eq!(
        original.settle_client(&mut f.pane),
        Ok(StopMuxEffect::EndCandidate)
    );
    assert!(original.finish(&mut f.pane));
}

#[test]
fn only_a_verified_local_candidate_without_a_hold_can_be_discarded() {
    let f = Fixture::new();
    let capture = |pane: &SessionTerminal, admitted, client| {
        StopSelection::capture(&f.subject, pane).candidate(
            pane,
            admitted,
            CandidateMux::Empty,
            client,
        )
    };
    for placement in [
        PanePlacement::Worker,
        PanePlacement::Remote,
        PanePlacement::Docker,
    ] {
        let other = SessionTerminal::new(placement, false, false, false);
        assert!(matches!(
            capture(&other, true, CandidateClient::Viewer),
            Err(CandidateError::Unavailable)
        ));
    }
    assert!(matches!(
        capture(&f.pane, true, CandidateClient::Unverified),
        Err(CandidateError::UnverifiedClient)
    ));
    assert!(matches!(
        capture(&f.pane, false, CandidateClient::Viewer),
        Err(CandidateError::Unavailable)
    ));
    assert!(capture(&f.pane, true, CandidateClient::Absent).is_ok());
    let discovered = SessionTerminal::new(PanePlacement::Local, true, false, false);
    assert!(matches!(
        capture(&discovered, true, CandidateClient::Viewer),
        Err(CandidateError::Unavailable)
    ));
    let mut recovering = terminal();
    let pending = capture(&recovering, true, CandidateClient::Absent).unwrap();
    let mut recovery = crate::employee_recovery::DispatchGate::default();
    assert!(recovering.retain_employee_recovery(&mut recovery));
    assert!(!pending.current(&recovering));
    assert!(matches!(
        capture(&recovering, true, CandidateClient::Absent),
        Err(CandidateError::Unavailable)
    ));
    let mut held = terminal();
    let selected = capture(&held, true, CandidateClient::Absent).unwrap();
    held.hold_unconfirmed_input();
    assert!(!selected.current(&held));
    assert!(matches!(
        capture(&held, true, CandidateClient::Absent),
        Err(CandidateError::Unavailable)
    ));
}
